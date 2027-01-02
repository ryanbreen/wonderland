//! Texts that are compared, side by side: Vim's reference manual, diff.txt. bu_lines finds out
//! where they differ. Here is how that looks: rows that stand for the lines that only another
//! text has, and windows that scroll together.
use crate::{
    display::Painted,
    edit::{Result, Visual},
    layout::Place,
    motion::Pos,
    paint::dressed,
};
use bu_lines::colors::{Look, Part};
use bu_lines::Compared;

/// How the cells of a line look that is not the same in all texts.
#[derive(Clone, Copy)]
pub(crate) struct Marked {
    pub line: Look,
    /// The bytes that are other ones there.
    pub part: Option<(usize, usize, Look)>,
}

impl Visual {
    /// How many rows stand above a line for lines that only others have, as many as the window
    /// can show.
    pub(crate) fn missing_above(&self, row: usize) -> usize {
        let all = self.editor.fillers(row);
        if all == 0
            || self
                .editor
                .closed_fold(row)
                .is_some_and(|fold| fold.0 < row)
        {
            return 0;
        }
        let shown = match self.filled {
            Some((top, shown)) if row == self.top && top == row => shown,
            _ => all,
        };
        shown.min(all).min(self.height.saturating_sub(1))
    }

    /// What those rows have in front of the text.
    pub(crate) fn before_missing(&self) -> Vec<u8> {
        let (folds, margin) = (self.fold_width(), self.margin());
        let column = dressed(self.look_of(Part::FoldColumn), &vec![b' '; folds]);
        let numbers = dressed(self.look_of(Part::LineNr), &vec![b' '; margin - folds]);
        [column, numbers].concat()
    }
    /// The rows for such lines.
    pub(crate) fn missing_rows(&self, count: usize) -> Vec<Painted> {
        if count == 0 {
            return Vec::new();
        }
        let (width, margin) = (self.width(), self.margin());
        let sign = self.fill_chars().diff.to_string();
        let rest = sign.repeat(width - margin.min(width));
        let rest = dressed(self.look_of(Part::DiffDelete), rest.as_bytes());
        let row = Painted {
            text: [self.before_missing(), rest].concat(),
            cells: width,
        };
        vec![row; count]
    }

    /// How a line of the comparison looks.
    pub(crate) fn marked_line(&self, row: usize) -> Option<Marked> {
        Some(match self.editor.compared_line(row)? {
            Compared::Added => Marked {
                line: self.look_of(Part::DiffAdd),
                part: None,
            },
            Compared::Changed(from, to) => Marked {
                line: self.look_of(Part::DiffChange),
                part: Some((from, to, self.look_of(Part::DiffText))).filter(|_| from < to),
            },
        })
    }

    /// Scroll a window so that its lines are beside those of the window with the cursor, whose
    /// first row is some way down in what all of the texts have together.
    pub(crate) fn scroll_beside(&mut self, common: usize) {
        let (row, fill) = self.editor.row_in_common(common);
        let start = self.editor.fold_start(row);
        self.top = start;
        self.filled = Some((start, fill)).filter(|_| start == row);
        self.skip = 0;
        let row = self.within(self.pos.row);
        self.pos = self.clamp(Pos::new(row, self.pos.col), false);
        self.scrolled = Some((self.top, self.editor.fold_start(row)));
    }
    /// How far down the first row of this window is.
    pub(crate) fn common_top(&self) -> usize {
        let common = self.editor.common_row(self.top);
        common - self.missing_above(self.top).min(common)
    }

    /// Compare the texts of all windows of the first page: the option -d.
    pub(crate) fn compare_all(&mut self) {
        for place in self.places() {
            // Measured: each cursor stays where its file has it until the first one moves.
            match place.id == self.windows.current {
                true => self.start_beside(),
                false => drop(self.in_window(&place, Visual::start_beside)),
            }
        }
        self.compare_windows();
    }

    fn start_beside(&mut self) {
        self.editor.compare_from_start();
        self.leads = self.editor.flag("cursorbind");
    }

    /// A key after z about folds, which goes for the other windows of a comparison too: Vim's
    /// reference manual, fold-diff.
    pub(crate) fn turn_folds(&mut self, key: u8, rows: (usize, usize), count: usize) -> Result<()> {
        let (own, version) = (self.editor.number(), self.editor.compared_version());
        let binds = version > 0 && self.editor.flag("scrollbind");
        let done = self.editor.fold_key(key, rows, count);
        if !binds || matches!(key, b'd' | b'D' | b'E' | b'f' | b'F') {
            return done;
        }
        for place in self.places() {
            if place.id == self.windows.current {
                continue;
            }
            self.in_window(&place, |vi| {
                if vi.editor.compared_version() != version || !vi.editor.flag("scrollbind") {
                    return;
                }
                let (first, last) = (
                    vi.editor.matching_line(own, rows.0),
                    vi.editor.matching_line(own, rows.1),
                );
                if let (Some(first), Some(last)) = (first, last) {
                    let end = vi.end();
                    // There may be no fold at that place.
                    let _ = vi
                        .editor
                        .fold_key(key, (first.min(end), last.min(end)), count);
                }
            });
        }
        done
    }

    /// Only one window is left whose text is compared, after another one closed.
    pub(crate) fn end_comparison(&mut self) {
        if !self.editor.comparison_closes() {
            return;
        }
        let others = self.windows.others.iter();
        let mut on: Vec<usize> = others
            .filter(|(_, window)| window.compares())
            .map(|(id, _)| *id)
            .collect();
        if self.editor.flag("diff") {
            on.push(self.windows.current);
        }
        let [last] = on[..] else {
            return;
        };
        if last == self.windows.current {
            self.editor.end_comparison();
            return;
        }
        let place: Option<Place> = self.places().into_iter().find(|place| place.id == last);
        if let Some(place) = place {
            self.in_window(&place, |vi| vi.editor.end_comparison());
        }
    }

    /// The commands do and dp.
    pub(crate) fn copy_change(
        &mut self,
        key: u8,
        count: usize,
        out: &mut dyn std::io::Write,
    ) -> Result<()> {
        let name = if key == b'o' { "diffget" } else { "diffput" };
        let line = match count {
            0 => name.to_owned(),
            count => format!("{name} {count}"),
        };
        self.run_quietly(line.as_bytes(), out)
    }
}
