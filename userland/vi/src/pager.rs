//! Output that has more than one line covers the text until a key is typed. Vim's reference
//! manual, message.txt: more-prompt and hit-enter.
use crate::display::PLAIN;
use crate::edit::Visual;
use bu_bytes::ByteSlice;
use bu_screen::Key;

/// What a command printed, and the last line of it that shows.
#[derive(Default)]
pub struct Pager {
    lines: Vec<Vec<u8>>,
    shown: usize,
}

impl Pager {
    pub fn new(lines: Vec<Vec<u8>>, rows: usize) -> Self {
        let shown = lines.len().min(rows.saturating_sub(1).max(1));
        Self { lines, shown }
    }

    pub fn is_at_end(&self) -> bool {
        self.shown == self.lines.len()
    }

    /// The lines that show, over what the screen had: it moves up by as many as came, less
    /// the one on the message line.
    pub fn screen(&self, text: &[Vec<u8>], rows: usize) -> Vec<Vec<u8>> {
        let room = rows.saturating_sub(1);
        let mut out: Vec<Vec<u8>> = Vec::with_capacity(rows);
        if self.lines.len() < room {
            let from = self.lines.len().min(text.len());
            out.extend(text[from..].iter().take(room - self.lines.len()).cloned());
        }
        out.resize(room.saturating_sub(self.lines.len()), Vec::new());
        let from = self.shown.saturating_sub(room);
        out.extend(self.lines[from..self.shown].iter().cloned());
        out
    }

    /// Move by some lines, as far as there are any.
    fn scroll(&mut self, by: isize, room: usize) {
        let least = self.lines.len().min(room);
        self.shown = (self.shown.saturating_add_signed(by)).clamp(least, self.lines.len());
    }
}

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
            // These are for more output, and there is none.
            Key::Byte(b'd' | b'f') | Key::PageDown => return After::Stay,
            _ if ended => return After::Command,
            _ => return After::Stay,
        };
        if by < 0 && self.lines.len() <= room {
            // All of it shows, so that this key is a command.
            return After::Command;
        }
        self.scroll(by, room);
        After::Stay
    }
}

impl Visual {
    /// Show a message that is too long for its line on several.
    pub(crate) fn fold_message(&mut self, (rows, cols): (usize, usize)) {
        if !self.said || self.pager.is_some() || self.message.len() < cols {
            return;
        }
        let (mut lines, mut line, mut column) = (Vec::new(), Vec::new(), 0);
        for (at, unit) in self.message.unit_indices() {
            let cells = PLAIN.cells(unit, column);
            if column + cells > cols {
                lines.push(std::mem::take(&mut line));
                column = 0;
            }
            line.extend_from_slice(&self.message[at..at + unit.width()]);
            column += cells;
        }
        if lines.is_empty() {
            return;
        }
        lines.push(line);
        self.pager = Some(Pager::new(lines, rows));
    }

    /// Take what a command printed: one line is a message, and more cover the text.
    pub(crate) fn print(&mut self, text: &[u8], rows: usize) {
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        let mut lines: Vec<_> = text.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
        const TABLES: [&[u8]; 4] = [b"Type Name", b"mark line", b" jump line", b"change line"];
        if TABLES.iter().any(|title| text.starts_with(title)) {
            // A table comes under its command.
            lines.insert(0, self.message.clone());
        }
        if let [line] = &lines[..] {
            let line = line.clone();
            self.say(line);
        } else {
            self.pager = Some(Pager::new(lines, rows));
        }
    }
}
