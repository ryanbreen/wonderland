//! The line that an answer is typed in, with the keys that Emacs has for one.
use crate::keys::Edit;

/// The most cuts that are kept.
const MOST: usize = 10;

#[derive(Default)]
pub(super) struct Line {
    text: Vec<u8>,
    at: usize,
}

/// What was cut, for this answer and later ones, and what was written of it last.
#[derive(Default)]
pub(super) struct Cuts {
    /// The last one is the newest.
    all: Vec<Vec<u8>>,
    /// Which one is in the line, and where it starts.
    written: Option<(usize, usize)>,
    /// Whether the last key cut something, which the next cut then belongs to.
    goes_on: bool,
}

impl Cuts {
    fn add(&mut self, part: &[u8], back: bool) {
        match self.all.last_mut().filter(|_| self.goes_on) {
            Some(last) if back => {
                last.splice(..0, part.iter().copied());
            }
            Some(last) => last.extend_from_slice(part),
            None => {
                if self.all.len() == MOST {
                    self.all.remove(0);
                }
                self.all.push(part.to_vec());
            }
        }
    }
}

fn is_letter(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte >= 0x80
}

impl Line {
    pub fn text(&self) -> &[u8] {
        &self.text
    }

    pub fn before(&self) -> &[u8] {
        &self.text[..self.at]
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.into();
        self.at = self.text.len();
    }

    /// Bytes at the cursor. Those of one character can come one by one.
    pub fn write(&mut self, bytes: &[u8]) {
        self.text.splice(self.at..self.at, bytes.iter().copied());
        self.at += bytes.len();
    }

    fn step(&self, from: usize, forward: bool) -> usize {
        let inside = |at: usize| self.text.get(at).is_some_and(|b| b & 0xc0 == 0x80);
        let mut at = from;
        loop {
            match forward {
                true if at < self.text.len() => at += 1,
                false if at > 0 => at -= 1,
                _ => return at,
            }
            if !inside(at) {
                return at;
            }
        }
    }

    /// Past the end of the word at a place, or the start of the one before it.
    fn word(&self, forward: bool) -> usize {
        let mut at = self.at;
        for in_word in [false, true] {
            while let Some(&byte) = self.text.get(if forward { at } else { at.wrapping_sub(1) }) {
                if is_letter(byte) != in_word {
                    break;
                }
                at = if forward { at + 1 } else { at - 1 };
            }
        }
        at
    }

    fn cut(&mut self, to: usize, cuts: &mut Cuts) {
        let part: Vec<u8> = self.text.drain(self.at.min(to)..self.at.max(to)).collect();
        if !part.is_empty() {
            cuts.add(&part, to < self.at);
        }
        self.at = self.at.min(to);
    }

    pub fn edit(&mut self, edit: Edit, cuts: &mut Cuts) {
        let is_cut = matches!(
            edit,
            Edit::Kill | Edit::KillBack | Edit::KillWord | Edit::KillBackWord
        );
        let written = cuts.written.take();
        match edit {
            Edit::Back => self.at = self.step(self.at, false),
            Edit::Forward => self.at = self.step(self.at, true),
            Edit::BackWord => self.at = self.word(false),
            Edit::ForwardWord => self.at = self.word(true),
            Edit::Start => self.at = 0,
            Edit::End => self.at = self.text.len(),
            Edit::Delete => {
                self.text.drain(self.at..self.step(self.at, true));
            }
            Edit::Rubout => {
                let start = self.step(self.at, false);
                self.text.drain(start..self.at);
                self.at = start;
            }
            Edit::Kill => self.cut(self.text.len(), cuts),
            Edit::KillBack => self.cut(0, cuts),
            Edit::KillWord => self.cut(self.word(true), cuts),
            Edit::KillBackWord => self.cut(self.word(false), cuts),
            Edit::Tab => self.write(b"\t"),
            Edit::Swap => {
                // At the end, the last two.
                let middle = if self.at == self.text.len() {
                    self.step(self.at, false)
                } else {
                    self.at
                };
                let start = self.step(middle, false);
                let end = self.step(middle, true);
                if start < middle {
                    self.text[start..end].rotate_left(middle - start);
                    self.at = end;
                }
            }
            Edit::Yank => {
                if let Some(last) = cuts.all.len().checked_sub(1) {
                    cuts.written = Some((last, self.at));
                    self.write(&cuts.all[last]);
                }
            }
            Edit::YankPop => {
                if let Some((which, start)) = written {
                    self.text.drain(start..self.at);
                    self.at = start;
                    let next = which.checked_sub(1).unwrap_or(cuts.all.len() - 1);
                    cuts.written = Some((next, start));
                    self.write(&cuts.all[next]);
                }
            }
            _ => {}
        }
        cuts.goes_on = is_cut;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_cut_and_written_again() {
        let (mut line, mut cuts) = (Line::default(), Cuts::default());
        let mut then = |line: &mut Line, edits: &[Edit]| {
            for &edit in edits {
                line.edit(edit, &mut cuts);
            }
            let after = &line.text[line.at..];
            let text = [line.before(), b"|", after].concat();
            String::from_utf8(text).unwrap()
        };
        line.write("café au lait".as_bytes());
        assert_eq!(then(&mut line, &[Edit::Swap]), "café au lati|");
        assert_eq!(then(&mut line, &[Edit::BackWord]), "café au |lati");
        assert_eq!(then(&mut line, &[Edit::KillBackWord]), "café |lati");
        assert_eq!(then(&mut line, &[Edit::Back, Edit::Rubout]), "caf| lati");
        assert_eq!(then(&mut line, &[Edit::Yank]), "cafau | lati");
        // Two cuts, one after the other, are one.
        assert_eq!(
            then(
                &mut line,
                &[Edit::End, Edit::KillBackWord, Edit::KillBackWord]
            ),
            "|"
        );
        assert_eq!(then(&mut line, &[Edit::Yank]), "cafau  lati|");
        assert_eq!(then(&mut line, &[Edit::YankPop]), "au |");
        assert_eq!(then(&mut line, &[Edit::Start, Edit::Swap]), "|au ");
    }
}
