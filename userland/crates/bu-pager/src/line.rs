//! less(1) LINE EDITING. The keys and what they do at the ends of a line and of
//! the history follow the captured screens.
use super::names;
use bu_bytes::ByteSlice;
use bu_screen::Key;

/// What a key did to the line.
#[derive(Debug, PartialEq, Eq)]
pub enum Edited {
    /// The line or the cursor changed.
    Changed,
    Bell,
    Cancel,
    Done,
    /// Nothing happened, and the next key goes on.
    Nothing,
}

#[derive(Default)]
pub struct Line {
    text: Vec<u8>,
    cursor: usize,
    /// After Escape, and after a key that makes the next one plain text.
    escape: bool,
    literal: bool,
    /// Whether TAB completes names of files.
    pub names: bool,
    /// Whether the line is a command of the shell.
    pub command: bool,
    /// The entry of the history that was in the line last, and how much of the
    /// line was typed before the search for one that starts with it.
    entry: Option<usize>,
    typed: Option<usize>,
    /// The names that TAB goes through: where the word starts, what was typed,
    /// and which one is in the line.
    choice: Option<(usize, Vec<Vec<u8>>, usize)>,
}

fn control(key: &Key) -> bool {
    matches!(key, Key::Modified(_, 4))
}

impl Line {
    pub fn text(&self) -> &[u8] {
        &self.text
    }
    pub fn before_cursor(&self) -> &[u8] {
        &self.text[..self.cursor]
    }
    pub fn after_cursor(&self) -> &[u8] {
        &self.text[self.cursor..]
    }
    /// Take the line, and start a new one.
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(self).text
    }

    fn insert(&mut self, bytes: &[u8]) -> Edited {
        self.text
            .splice(self.cursor..self.cursor, bytes.iter().copied());
        self.cursor += bytes.len();
        Edited::Changed
    }
    fn delete(&mut self, from: usize, to: usize) -> Edited {
        if from == to {
            return Edited::Bell;
        }
        self.text.drain(from..to);
        self.cursor = from;
        Edited::Changed
    }
    fn go(&mut self, to: usize) -> Edited {
        if to == self.cursor {
            return Edited::Bell;
        }
        self.cursor = to;
        Edited::Changed
    }

    fn left(&self) -> usize {
        let before = self.text[..self.cursor].unit_indices().last();
        before.map_or(0, |(at, _)| at)
    }
    fn right(&self) -> usize {
        let after = self.text[self.cursor..].units().next();
        self.cursor + after.map_or(0, |unit| unit.width())
    }
    /// The start of the word at the cursor, or of the one before it.
    fn word_left(&self) -> usize {
        let before = &self.text[..self.cursor];
        let end = before
            .iter()
            .rposition(|&c| c != b' ')
            .map_or(0, |at| at + 1);
        let gap = before[..end].iter().rposition(|&c| c == b' ');
        gap.map_or(0, |at| at + 1)
    }
    /// The start of the next word, or the end of the line.
    fn word_right(&self) -> usize {
        let rest = &self.text[self.cursor..];
        let gap = rest.iter().position(|&c| c == b' ').unwrap_or(rest.len());
        let next = rest[gap..].iter().position(|&c| c != b' ');
        next.map_or(self.text.len(), |at| self.cursor + gap + at)
    }
    /// The end of the run of spaces, or of other characters, at the cursor.
    fn run_right(&self) -> usize {
        let rest = &self.text[self.cursor..];
        let space = rest.first() == Some(&b' ');
        let end = rest.iter().position(|&c| (c == b' ') != space);
        self.cursor + end.unwrap_or(rest.len())
    }
    fn run_left(&self) -> usize {
        let before = &self.text[..self.cursor];
        let space = before.last() == Some(&b' ');
        let start = before.iter().rposition(|&c| (c == b' ') != space);
        start.map_or(0, |at| at + 1)
    }

    /// Go to the next older or newer entry that starts with what was typed.
    fn walk(&mut self, past: &[Vec<u8>], older: bool) -> Edited {
        let at = self.entry.unwrap_or(past.len());
        let typed = *self.typed.get_or_insert(self.cursor);
        let start = &self.text[..typed.min(self.text.len())];
        let fits = |i: &usize| past[*i].starts_with(start);
        let next = if older {
            (0..at.min(past.len())).rev().find(fits)
        } else {
            (at + 1..past.len()).find(fits)
        };
        let Some(next) = next else {
            return Edited::Bell;
        };
        self.text.clone_from(&past[next]);
        self.cursor = self.text.len();
        self.entry = Some(next);
        Edited::Changed
    }

    /// Put the next or the previous name in the place of the word, or all names.
    fn complete(&mut self, step: isize, all: bool) -> Edited {
        let (start, list, at) = match self.choice.take() {
            Some((start, list, at)) if !all => {
                let len = list.len() as isize;
                (start, list, (at as isize + step).rem_euclid(len) as usize)
            }
            _ => {
                let start = names::word(self.before_cursor());
                let word = &self.text[start..self.cursor];
                let mut list = names::complete(word, self.command);
                if list.is_empty() {
                    return Edited::Bell;
                }
                if !all {
                    // Behind the last name comes what was typed.
                    list.push(word.to_vec());
                }
                let first = if step < 0 { list.len() - 2 } else { 0 };
                (start, list, first)
            }
        };
        let text = if all {
            list.join(b" ".as_slice())
        } else {
            list[at].clone()
        };
        self.text.splice(start..self.cursor, text.iter().copied());
        self.cursor = start + text.len();
        if !all {
            self.choice = Some((start, list, at));
        }
        Edited::Changed
    }

    /// `past` is the history that goes with the prompt, the oldest line first.
    pub fn key(&mut self, key: Key, past: &[Vec<u8>]) -> Edited {
        if std::mem::take(&mut self.literal) {
            return match key {
                Key::Byte(c) => self.insert(&[c]),
                Key::Enter => self.insert(b"\r"),
                Key::Escape => self.insert(b"\x1b"),
                Key::Backspace => self.insert(b"\x7f"),
                _ => Edited::Nothing,
            };
        }
        let escape = std::mem::take(&mut self.escape);
        let walks = match key {
            Key::Up | Key::Down => true,
            Key::Byte(b'k' | b'j') => escape,
            _ => false,
        };
        if key == Key::Escape && !escape {
            self.escape = true;
            return Edited::Nothing;
        }
        if !walks {
            self.typed = None
        }
        let steps = matches!(key, Key::Byte(b'\t' | 15)) || matches!(key, Key::Modified(_, 1));
        if !steps {
            self.choice = None
        }
        match key {
            Key::Escape => {
                self.escape = true;
                self.insert(b"\x1b")
            }
            Key::Enter => Edited::Done,
            Key::Byte(7) => Edited::Cancel,
            Key::Byte(21) if self.text.is_empty() => Edited::Cancel,
            Key::Byte(21) => {
                self.text.clear();
                self.cursor = 0;
                Edited::Changed
            }
            Key::Up => self.walk(past, true),
            Key::Down => self.walk(past, false),
            Key::Home => self.go(0),
            Key::End => self.go(self.text.len()),
            Key::Backspace if escape => self.delete(self.run_left(), self.cursor),
            Key::Backspace if self.text.is_empty() => Edited::Cancel,
            Key::Backspace => self.delete(self.left(), self.cursor),
            Key::Delete if escape => self.delete(self.cursor, self.run_right()),
            Key::Delete => self.delete(self.cursor, self.right()),
            Key::Left if escape => self.go(self.word_left()),
            Key::Right if escape => self.go(self.word_right()),
            Key::Left => self.go(self.left()),
            Key::Right => self.go(self.right()),
            Key::Modified(ref inner, _) if control(&key) => match **inner {
                Key::Left => self.go(self.word_left()),
                Key::Right => self.go(self.word_right()),
                Key::Delete => self.delete(self.cursor, self.run_right()),
                Key::Backspace => self.delete(self.run_left(), self.cursor),
                _ => Edited::Bell,
            },
            Key::Modified(ref inner, 1) if **inner == Key::Byte(b'\t') && self.names => {
                self.complete(-1, false)
            }
            Key::Byte(b'\t') if self.names => self.complete(if escape { -1 } else { 1 }, false),
            Key::Byte(15) if self.names => self.complete(-1, false),
            Key::Byte(12) if self.names => self.complete(1, true),
            Key::Byte(1 | 22) => {
                self.literal = true;
                Edited::Nothing
            }
            Key::Byte(c) if escape => match c {
                b'k' => self.walk(past, true),
                b'j' => self.walk(past, false),
                b'h' => self.go(self.left()),
                b'l' => self.go(self.right()),
                b'b' => self.go(self.word_left()),
                b'w' => self.go(self.word_right()),
                b'0' => self.go(0),
                b'$' => self.go(self.text.len()),
                b'x' => self.delete(self.cursor, self.right()),
                b'X' => self.delete(self.cursor, self.run_right()),
                b'i' => Edited::Nothing,
                _ => self.insert(&[27, c]),
            },
            Key::Byte(c) => self.insert(&[c]),
            Key::Paste(text) => {
                // A line break in a paste does not end the line.
                let line = text
                    .iter()
                    .map(|&c| if matches!(c, 10 | 13) { b' ' } else { c });
                self.insert(&line.collect::<Vec<_>>())
            }
            _ => Edited::Bell,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Line {
        let mut line = Line::default();
        type_in(&mut line, text.as_bytes(), &[]);
        line
    }
    fn type_in(line: &mut Line, bytes: &[u8], past: &[Vec<u8>]) -> Edited {
        let mut last = Edited::Nothing;
        for &c in bytes {
            let key = match c {
                27 => Key::Escape,
                13 => Key::Enter,
                127 => Key::Backspace,
                c => Key::Byte(c),
            };
            last = line.key(key, past);
        }
        last
    }

    #[test]
    fn words_are_what_spaces_separate() {
        let mut line = typed("a b-c  def");
        for start in [7, 2, 0] {
            type_in(&mut line, b"\x1bb", &[]);
            assert_eq!(line.before_cursor().len(), start);
        }
        assert_eq!(type_in(&mut line, b"\x1bb", &[]), Edited::Bell);
        for start in [2, 7, 10] {
            type_in(&mut line, b"\x1bw", &[]);
            assert_eq!(line.before_cursor().len(), start);
        }
        type_in(&mut line, b"\x1b\x7f", &[]);
        assert_eq!(line.text(), b"a b-c  ");
        type_in(&mut line, b"\x1b\x7f", &[]);
        assert_eq!(line.text(), b"a b-c");
        type_in(&mut line, b"\x1b0\x1bX", &[]);
        assert_eq!(line.text(), b" b-c");
    }

    #[test]
    fn the_history_keeps_to_what_was_typed() {
        let past = ["one", "two", "three", "on"].map(|s| s.as_bytes().to_vec());
        let mut line = typed("o");
        type_in(&mut line, b"\x1bk", &past);
        assert_eq!(line.text(), b"on");
        type_in(&mut line, b"\x1bk", &past);
        assert_eq!(line.text(), b"one");
        assert_eq!(type_in(&mut line, b"\x1bk", &past), Edited::Bell);
        type_in(&mut line, b"\x1bj", &past);
        assert_eq!(line.text(), b"on");
        assert_eq!(type_in(&mut line, b"\x1bj", &past), Edited::Bell);
        assert_eq!(type_in(&mut line, b"\r", &past), Edited::Done);
    }
}
