//! Output that has more than one line covers the text until a key is typed. Vim's reference
//! manual, message.txt: more-prompt and hit-enter.
use crate::display::{clip, one_row, part_of, PLAIN};
use crate::edit::{Cut, Visual};
use bu_bytes::{ByteSlice, Unit};
use bu_lines::colors::Part;
use bu_screen::Key;

/// What a command printed, and the last line of it that shows.
#[derive(Clone, Default)]
pub struct Pager {
    lines: Vec<Vec<u8>>,
    shown: usize,
    /// The look of all lines, which are one message.
    pub(crate) whole: Option<Part>,
    /// The last key did nothing, so that the last row says which keys there are.
    pub(crate) lost: bool,
}

impl Pager {
    pub fn new(lines: Vec<Vec<u8>>, rows: usize) -> Self {
        let shown = lines.len().min(rows.saturating_sub(1).max(1));
        Self {
            lines,
            shown,
            whole: None,
            lost: false,
        }
    }

    /// The last row of the screen.
    pub(crate) fn prompt(&self) -> &'static str {
        match () {
            () if self.is_at_end() => crate::CONTINUE,
            () if self.lost => MORE_KEYS,
            () => "-- More --",
        }
    }

    /// Leave out what has not been seen yet.
    pub(crate) fn cut(&mut self) {
        self.lines.truncate(self.shown);
    }

    pub fn is_at_end(&self) -> bool {
        self.shown == self.lines.len()
    }

    /// The lines that show, over what the screen had: it moves up by as many as came, less
    /// the one on the message line. Each of them gets its look.
    pub fn screen(
        &self,
        text: &[Vec<u8>],
        rows: usize,
        cols: usize,
        look: impl Fn(&[u8]) -> Vec<u8>,
    ) -> Vec<Vec<u8>> {
        let room = rows.saturating_sub(1);
        let mut out: Vec<Vec<u8>> = Vec::with_capacity(rows);
        if self.lines.len() < room {
            let left = room - self.lines.len();
            let from = text.len().saturating_sub(left);
            let left = text[from..].iter();
            out.extend(left.map(|row| clip(row, cols)));
        }
        out.resize(room.saturating_sub(self.lines.len()), Vec::new());
        let from = self.shown.saturating_sub(room);
        let lines = &self.lines[from..self.shown];
        out.extend(lines.iter().map(|line| look(&one_row(line, 0, cols))));
        out
    }

    /// Move by some lines, as far as there are any.
    fn scroll(&mut self, by: isize, room: usize) {
        let least = self.lines.len().min(room);
        self.shown = (self.shown.saturating_add_signed(by)).clamp(least, self.lines.len());
    }
}

const MORE_KEYS: &str = "-- More -- SPACE/d/j: screen/page/line down, b/u/k: up, q: quit ";

/// What a key does to the output.
pub enum After {
    Stay,
    /// The text comes back, and the key is used up.
    Done,
    /// The text comes back, and the key is a command.
    Command,
}

impl Pager {
    pub fn key(&mut self, key: &Key, rows: usize) -> After {
        let room = rows.saturating_sub(1).max(1);
        let (page, half) = (room as isize, (room / 2).max(1) as isize);
        let ended = self.is_at_end();
        let fits = self.lines.len() <= room;
        self.lost = false;
        let by = match key {
            Key::Byte(b'k') | Key::Up | Key::Backspace => -1,
            Key::Byte(b'u') => -half,
            Key::Byte(b'b') | Key::PageUp => -page,
            Key::Byte(b'g') => isize::MIN,
            Key::Byte(b'j') | Key::Down if !ended => 1,
            Key::Enter if !ended => 1,
            Key::Byte(b'd') if !ended => half,
            Key::Byte(b' ' | b'f') | Key::PageDown if !ended => page,
            Key::Byte(b'G') if !ended => isize::MAX,
            Key::Byte(b':') => return After::Command,
            Key::Byte(b'q' | 3) | Key::Escape if !ended => return After::Done,
            Key::Enter | Key::Byte(b' ' | 3) | Key::Escape => return After::Done,
            // Measured: these are for more output after some of it has scrolled away.
            Key::Byte(b'd' | b'f' | b'j') | Key::PageDown | Key::Down if !fits => {
                return After::Stay
            }
            _ if ended => return After::Command,
            _ => {
                self.lost = true;
                return After::Stay;
            }
        };
        self.scroll(by, room);
        After::Stay
    }
}

impl Visual {
    /// Whether a message loses a part where it is too long: all but errors and lists do.
    fn is_cut(&self) -> bool {
        let error = matches!(part_of(&self.message), Some(Part::ErrorMsg | Part::LineNr));
        self.cut != Cut::Never && !error && !self.message.contains(&b'\n')
    }

    /// The columns that a message has before the ruler and the keys of a command.
    pub(crate) fn message_room(&self, cols: usize) -> usize {
        let status = match self.editor.num("laststatus") {
            0 => false,
            1 => self.windows.are_many(),
            _ => true,
        };
        // Measured: the ruler is in the status line if there is one.
        let ruler = match status {
            true => 1,
            false if self.editor.flag("ruler") => 19 - usize::from(self.editor.flag("showcmd")),
            false => 1,
        };
        let keys = match (self.editor.flag("showcmd"), self.windows.early) {
            (true, true) => 28,
            (true, false) => 11,
            _ => 0,
        };
        cols.saturating_sub(ruler + keys) + (self.message_rows() - 1) * cols
    }

    /// The message as it fits before the ruler and the keys of a command.
    pub(crate) fn short_message(&self) -> std::borrow::Cow<'_, [u8]> {
        let room = self.message_room(self.screen.1);
        let width = PLAIN.width(&self.message);
        if !self.is_cut() || width <= room || room == 0 {
            return (&self.message[..]).into();
        }
        let from = |start| crate::display::one_row(&self.message, start, width);
        if room < 4 || self.message[0] == b'"' && self.cut != Cut::Middle {
            return [b"<", &from(width + 1 - room)[..]].concat().into();
        }
        crate::display::cut_middle(&self.message, room, (room - 3) / 2).into()
    }

    /// Show a message that is too long for its line on several.
    pub(crate) fn fold_message(&mut self, (rows, cols): (usize, usize)) {
        let room = match self.cut {
            Cut::Never => self.message_room(cols) + 1,
            _ => cols,
        };
        if self.message.contains(&b'\n') && self.has_room(&folded(&self.message, cols)) {
            return;
        }
        if self.said && self.pager.is_none() && self.message.contains(&b'\n') {
            let lines = std::mem::take(&mut self.message);
            self.print(&lines, rows);
            return;
        }
        // Measured: what a command says after more than one line of output comes below that,
        // but the text is back for a command that says nothing, and for a file that is read.
        let wrote = [&b" written"[..], b" appended", b" [w]", b" [a]"];
        let wrote = wrote.iter().any(|end| self.message.ends_with(end));
        let from_file = self.cut == Cut::Middle || self.message.starts_with(b"\"") && !wrote;
        let echo = self.message.starts_with(b":") || self.message.is_empty();
        let covered = self.covered.is_some() && !from_file && !echo;
        if self.covered.is_some() && echo {
            self.message.clear();
        }
        if !self.said || self.pager.is_some() || self.is_cut() && !covered {
            return;
        }
        if self.editor.question().is_some() {
            return;
        }
        if self.message.len() < room && !covered {
            return;
        }
        let lines = folded(&self.message, cols);
        let fits = lines.len() <= self.message_rows() && PLAIN.width(&self.message) < room;
        if fits && !covered {
            return;
        }
        let mut pager = Pager::new(lines, rows);
        pager.whole = part_of(&self.message);
        self.pager = Some(pager);
    }

    /// Whether some rows fit where the messages are, with the ruler after the last of them.
    fn has_room(&self, lines: &[Vec<u8>]) -> bool {
        let rows = self.message_rows();
        let last = lines.last().map_or(0, |line| PLAIN.width(line));
        let room = self.message_room(self.screen.1) - (rows - 1) * self.screen.1;
        lines.len() < rows || rows > 1 && lines.len() == rows && last <= room
    }

    /// Take what a command printed: one line is a message, and more cover the text.
    pub(crate) fn print(&mut self, text: &[u8], rows: usize) {
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        let mut lines: Vec<Vec<u8>> = text.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
        // A text that has scrolled took the command off the message line.
        let command = match self.message.is_empty() {
            true => [b":", self.editor.last_command()].concat(),
            false => self.message.clone(),
        };
        const TABLES: [&[u8]; 4] = [b"Type Name", b"mark line", b" jump line", b"change line"];
        if std::mem::take(&mut self.editor.table)
            || TABLES.iter().any(|title| text.starts_with(title))
        {
            // A table comes under its command.
            lines.insert(0, command.clone());
        }
        if let ([line], None) = (&lines[..], &self.covered) {
            let line = line.clone();
            self.say(line);
            self.cut = Cut::Never;
            return;
        }
        // A line that is wider than the screen goes on in the next row.
        let cols = self.screen.1;
        let mut lines: Vec<_> = lines.iter().flat_map(|line| folded(line, cols)).collect();
        if self.covered.is_none() && self.has_room(&lines) {
            self.say(lines.join(&b'\n'));
            self.cut = Cut::Never;
            return;
        }
        let long = lines.len() >= rows && !TABLES.iter().any(|title| text.starts_with(title));
        if long {
            // The command is above the output, out of sight until that moves back.
            lines.insert(0, command);
        }
        let mut pager = Pager::new(lines, rows);
        pager.shown += usize::from(long);
        if !self.editor.flag("more") {
            pager.shown = pager.lines.len();
        }
        self.printed = Some(pager.clone());
        self.pager = Some(pager);
    }
}

/// The rows that a line takes on a screen of some width, without one of no width.
pub(crate) fn folded(text: &[u8], cols: usize) -> Vec<Vec<u8>> {
    let (mut lines, mut line, mut column) = (Vec::new(), Vec::new(), 0);
    for (at, unit) in text.unit_indices() {
        if unit == Unit::Scalar('\n') {
            lines.push(std::mem::take(&mut line));
            column = 0;
            continue;
        }
        let cells = PLAIN.cells(unit, column);
        if column > 0 && column + cells > cols && cols > 0 {
            lines.push(std::mem::take(&mut line));
            column = 0;
        }
        line.extend_from_slice(&text[at..at + unit.width()]);
        column += cells;
    }
    lines.push(line);
    lines
}
