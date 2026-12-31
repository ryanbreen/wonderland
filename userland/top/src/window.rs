//! top(1) §5: the four windows, and what each keeps of its own.
use super::{
    columns::{index, FIELDS},
    line::Look,
    Filter, Options, Predicate,
};
use std::{
    collections::BTreeSet,
    ops::{Deref, DerefMut},
};

/// How a summary is drawn: as text, or as a graph of bars or blocks.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) enum Style {
    #[default]
    Text,
    Bars,
    Blocks,
}
/// The next state of the four that `t` and `m` go through, the last being hidden.
pub(super) fn turn(style: &mut Style, hidden: &mut bool) {
    (*style, *hidden) = match (*style, *hidden) {
        (_, true) => (Style::Text, false),
        (Style::Text, _) => (Style::Bars, false),
        (Style::Bars, _) => (Style::Blocks, false),
        (Style::Blocks, _) => (Style::Text, true),
    };
}

/// What `Z` gives a color, by its place in `Window::colors`.
pub(super) const SUMMARY: usize = 0;
pub(super) const MESSAGE: usize = 1;
pub(super) const HEAD: usize = 2;
pub(super) const TASK: usize = 3;

#[derive(Default)]
pub struct Window {
    pub(super) name: Vec<u8>,
    /// The number of each field, and whether it is shown.
    pub(super) fields: Vec<(usize, bool)>,
    pub(super) order: usize,
    pub(super) ascending: bool,
    pub(super) forest: bool,
    pub(super) limit: usize,
    /// The task display is hidden while all windows are shown.
    pub(super) off: bool,
    pub(super) active: bool,
    pub(super) cumulative: bool,
    pub(super) args: bool,
    pub(super) no_bold: bool,
    pub(super) mark_running: bool,
    pub(super) mark_sort: bool,
    /// Marks are bold and not reverse.
    pub(super) emphasis: bool,
    pub(super) color: bool,
    pub(super) colors: [u8; 4],
    pub(super) numeric_left: bool,
    pub(super) text_right: bool,
    pub(super) coordinates: bool,
    pub(super) hide_load: bool,
    pub(super) hide_cpu: bool,
    pub(super) hide_memory: bool,
    pub(super) cpu_style: Style,
    pub(super) memory_style: Style,
    pub(super) cores: bool,
    /// The memory nodes below the line for all processors, or the one that `3` chose.
    pub(super) nodes: bool,
    /// How many processors share a line.
    pub(super) adjacent: usize,
    /// How many processors are added up.
    pub(super) combine: usize,
    pub(super) kinds: u8,

    pub(super) filter: Option<Filter>,
    /// The newest is last.
    pub(super) predicates: Vec<Predicate>,
    pub(super) offset: usize,
    pub(super) column: usize,
    /// Cells of the last field that are scrolled away.
    pub(super) shift: usize,
    /// The one task to show with its children, and the offset from before.
    pub(super) focus: Option<(u32, usize)>,
    pub(super) collapsed: BTreeSet<u32>,
    pub(super) search: Vec<u8>,
}

impl Deref for Options {
    type Target = Window;
    fn deref(&self) -> &Window {
        &self.windows[self.current]
    }
}
impl DerefMut for Options {
    fn deref_mut(&mut self) -> &mut Window {
        &mut self.windows[self.current]
    }
}

// The windows of the reference as W writes them. A name with - is hidden, and the
// fields that are not named follow in their order, hidden.
const WINDOWS: [(&str, &str, [u8; 4], &str); 4] = [
    (
        "Def",
        "%CPU",
        [1, 1, 3, 1],
        "PID USER PR NI VIRT RES SHR S %CPU %MEM TIME+ COMMAND",
    ),
    (
        "Job",
        "PID",
        [6, 6, 7, 6],
        "PID PPID TIME+ %CPU %MEM -USER PR NI S VIRT RES -SHR -SWAP UID COMMAND",
    ),
    (
        "Mem",
        "%MEM",
        [5, 5, 4, 5],
        "PID %MEM VIRT -SWAP RES CODE DATA SHR nMaj -OOMs -nMin -ENVIRON nDRT -S -PR -NI %CPU COMMAND",
    ),
    (
        "Usr",
        "USER",
        [3, 3, 2, 3],
        "PID PPID UID USER RUSER TTY TIME+ %CPU %MEM S COMMAND",
    ),
];

impl Window {
    pub(super) fn new(i: usize) -> Self {
        let (name, order, colors, layout) = WINDOWS[i];
        let mut fields: Vec<_> = layout
            .split_ascii_whitespace()
            .map(|word| {
                let name = word.strip_prefix('-');
                (index(name.unwrap_or(word)), name.is_none())
            })
            .collect();
        for i in 0..FIELDS.len() {
            if fields.iter().all(|f| f.0 != i) {
                fields.push((i, false));
            }
        }
        Self {
            name: name.into(),
            fields,
            order: index(order),
            colors,
            mark_running: true,
            emphasis: true,
            adjacent: 1,
            combine: 1,
            ..Self::default()
        }
    }
    /// What `=` does.
    pub(super) fn reset(&mut self) {
        self.off = false;
        self.active = false;
        self.limit = 0;
        self.filter = None;
        self.predicates.clear();
        self.collapsed.clear();
        self.focus = None;
        self.combine = 1;
        self.search.clear();
        self.home();
    }
    pub(super) fn home(&mut self) {
        self.offset = 0;
        self.column = 0;
        self.shift = 0;
    }
    pub(super) fn visible(&self) -> impl Iterator<Item = usize> + '_ {
        self.fields.iter().filter(|f| f.1).map(|f| f.0)
    }
    pub(super) fn sort_by(&mut self, field: usize) {
        self.order = field;
        self.forest = false;
    }

    pub(super) fn colored(&self, part: usize) -> Look {
        Look {
            color: self.color.then_some(self.colors[part]),
            ..Look::default()
        }
    }
    pub(super) fn strong(&self, part: usize) -> Look {
        Look {
            bold: !self.no_bold,
            ..self.colored(part)
        }
    }
    /// A question. Without bold text, it has no color either.
    pub(super) fn asking(&self) -> Look {
        if self.no_bold {
            Look::default()
        } else {
            self.strong(MESSAGE)
        }
    }
    pub(super) fn reversed(&self, part: usize) -> Look {
        Look {
            reverse: true,
            ..self.colored(part)
        }
    }
    /// Numbers and prompts stand out without a color.
    pub(super) fn plain_strong(&self) -> Look {
        Look {
            bold: !self.no_bold,
            ..Look::default()
        }
    }
    /// How the task that runs, or the column that is sorted, stands out.
    pub(super) fn marked(&self) -> Look {
        if self.emphasis {
            self.strong(TASK)
        } else {
            self.reversed(TASK)
        }
    }
}
