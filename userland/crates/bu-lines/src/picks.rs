//! Lists that end with a question for the number of a line in them: the definitions of a tag,
//! and the files of earlier sessions. Vim's reference manual, :tselect and :browse.
use super::{
    commands::Later,
    read_line, seen,
    tags::{Definition, Tags},
    Editor, Input, Result, WRITE,
};
use std::{io::Write, rc::Rc};

/// What the last line of such a list asks.
pub const PICK: &str = "Type number and <Enter> (q or empty cancels): ";

/// The first column of a tag's name, and of what is below it.
const NAME: usize = 13;
const BELOW: usize = 15;

/// Where a tag is shown: in this window, in a new one, or in the preview window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shows {
    Here,
    Window,
    Preview,
}

/// A question that waits for its answer.
pub(crate) enum Picking {
    Tag {
        name: Vec<u8>,
        all: Rc<[Definition]>,
        /// The place on the tag stack that the answer changes. Without it the answer comes on
        /// top of the stack.
        visit: Option<usize>,
        shows: Shows,
        force: bool,
    },
    /// A word at a place, and what can take its place.
    Word {
        place: (usize, usize),
        hints: Vec<super::spell::Hint>,
    },
    /// Files by their numbers in :oldfiles.
    File { most: usize, force: bool },
}

impl Editor {
    /// Whether a list waits for a number.
    pub fn picks(&self) -> bool {
        self.picking.is_some()
    }
    /// Take the number that was typed for the list, where one that is not in it is for nothing,
    /// and run what waited for it. Measured: without a number, after Ctrl-C, that does not run.
    pub fn pick(&mut self, number: Option<usize>, out: &mut dyn Write) -> Result<()> {
        let Some(mut waiting) = self.picking.take() else {
            return Ok(());
        };
        let Some(number) = number else {
            self.later.clear();
            self.settle_text();
            return Ok(());
        };
        waiting.number(number);
        self.later.push_front(waiting);
        self.go_on(out)
    }

    /// Ask for a number: the screen does that when the list shows, and without a screen the
    /// next line of the input is the answer.
    pub(crate) fn ask_to_pick(
        &mut self,
        picking: Picking,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.ask {
            self.picking = Some(self.at_this_place(Later::Pick(picking, 0)));
            return Ok(());
        }
        out.write_all(PICK.as_bytes())
            .and_then(|()| out.flush())
            .map_err(|_| WRITE)?;
        let line = read_line(input.answers)?.unwrap_or_default();
        let digits: Vec<_> = line.into_iter().filter(u8::is_ascii_digit).collect();
        let number = std::str::from_utf8(&digits)
            .ok()
            .and_then(|n| n.parse().ok());
        self.picked(picking, number.unwrap_or(0), input, out)
    }

    pub(crate) fn picked(
        &mut self,
        picking: Picking,
        number: usize,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let most = match &picking {
            Picking::Tag { all, .. } => all.len(),
            Picking::File { most, .. } => *most,
            Picking::Word { hints, .. } => hints.len(),
        };
        if !(1..=most).contains(&number) {
            return Ok(());
        }
        let (name, all, visit, shows, force) = match picking {
            Picking::File { force, .. } => {
                let name = format!("#<{number}");
                return self.file_command(b'e', None, name.as_bytes(), force, out);
            }
            Picking::Word { place, hints } => return self.put_hint(place, &hints[number - 1]),
            Picking::Tag {
                name,
                all,
                visit,
                shows,
                force,
            } => (name, all, visit, shows, force),
        };
        match shows {
            Shows::Here => {
                return self.go_to_definition(&name, all, visit, number, force, out);
            }
            Shows::Preview => return self.preview_definition(name, all, number, force, out),
            Shows::Window => {}
        }
        let from = self.number;
        self.make_window(false, None, b"", out)?;
        let made = self.window_id;
        let result = self.go_to_definition(&name, all, visit, number, force, out);
        self.settle_window(from, made, result, None, input, out)
    }

    /// :tselect, and :tjump, which goes to the only definition without a question.
    pub(crate) fn choose_tag(
        &mut self,
        what: Tags,
        shows: Shows,
        name: &[u8],
        force: bool,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let (name, all, visit, which) = match (shows, name) {
            (Shows::Preview, b"") => {
                let (name, all, which) = self.previewed()?;
                (name, all, None, which)
            }
            _ => self.definitions_of(name)?,
        };
        let one = all.len() == 1;
        let table = self.table_of_definitions(&all, which);
        let picking = Picking::Tag {
            name,
            all,
            visit,
            shows,
            force,
        };
        if what == Tags::Jump && one {
            return self.picked(picking, 1, input, out);
        }
        out.write_all(&table).map_err(|_| WRITE)?;
        self.ask_to_pick(picking, input, out)
    }

    /// The list of :tselect. Measured: a line of extra fields ends one column before the
    /// screen does, and one of the text at its end.
    fn table_of_definitions(&self, all: &[Definition], current: usize) -> Vec<u8> {
        let cols = self.cols.unwrap_or(80);
        let longest = all.iter().map(|one| bu_screen::columns(&seen(&one.name)));
        let most = cols.saturating_sub(25).max(18);
        let width = (longest.max().unwrap_or(0) + 2).clamp(18, most);
        let mut table = format!("{:NAME$}{:width$}file\n", "  # pri kind", "tag").into_bytes();
        for (at, one) in all.iter().enumerate() {
            let sign = |set: bool, sign: char| if set { sign } else { ' ' };
            let mark = sign(at + 1 == current, '>');
            let exact = sign(one.exact, 'F');
            let (own, here) = (sign(one.own, 'S'), sign(one.here, 'C'));
            table.extend(format!("{mark}{:2} {exact}{own}{here} ", at + 1).bytes());
            let mut name = seen(&one.kind).into_owned();
            name.resize(
                name.len() + 5usize.saturating_sub(bu_screen::columns(&name)),
                b' ',
            );
            name.extend_from_slice(&seen(&one.name));
            table.extend_from_slice(&name);
            match (width + 5).checked_sub(bu_screen::columns(&name)) {
                Some(rest) => table.resize(table.len() + rest, b' '),
                None => table.extend_from_slice(format!("\n{:24}", "").as_bytes()),
            }
            table.extend_from_slice(&seen(&one.path));
            table.push(b'\n');
            if !one.fields.is_empty() {
                wrap(
                    &seen(&one.fields.join(&b' ')),
                    cols.saturating_sub(1),
                    &mut table,
                );
            }
            wrap(&seen(&one.shown()), cols, &mut table);
        }
        table
    }
}

/// Add a text to a list, in as many lines as it takes below a tag's name.
fn wrap(text: &[u8], cols: usize, table: &mut Vec<u8>) {
    let room = cols.saturating_sub(BELOW).max(1);
    let mut col = room;
    for c in String::from_utf8_lossy(text).chars() {
        let mut bytes = [0; 4];
        let bytes = c.encode_utf8(&mut bytes).as_bytes();
        let cells = bu_screen::columns(bytes);
        if col + cells > room {
            if table.last() != Some(&b'\n') {
                table.push(b'\n');
            }
            table.resize(table.len() + BELOW, b' ');
            col = 0;
        }
        table.extend_from_slice(bytes);
        col += cells;
    }
    if col == room && text.is_empty() {
        table.resize(table.len() + BELOW, b' ');
    }
    table.push(b'\n');
}
