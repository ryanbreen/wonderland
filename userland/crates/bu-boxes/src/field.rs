//! A line of text that is edited. It keeps the bytes as they came, also those that are no
//! characters, and knows how each part looks.
use crate::text::{visible, width};
use bu_bytes::Charset;
use bu_locale::{units, wcwidth};

/// A character with the marks on it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Part {
    bytes: Vec<u8>,
    shown: String,
    columns: usize,
}
impl Part {
    fn new(bytes: &[u8]) -> Self {
        let shown = match bytes {
            b"\t" => " ".to_owned(),
            _ => visible(bytes),
        };
        Self {
            columns: width(&shown),
            shown,
            bytes: bytes.to_vec(),
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Field {
    parts: Vec<Part>,
    at: usize,
    /// The bytes of a character that has not come whole.
    begun: Vec<u8>,
    /// How far tab stops are from one another. Without them a tab is one blank.
    tab: Option<usize>,
}

impl Field {
    /// The cursor is behind the text.
    pub fn new(text: &[u8]) -> Self {
        let mut field = Self::default();
        field.insert(text);
        field
    }
    pub fn with_tabs(text: &[u8], tab: usize) -> Self {
        let mut field = Self::new(text);
        field.tab = Some(tab.max(1));
        field
    }
    pub fn bytes(&self) -> Vec<u8> {
        self.parts.iter().flat_map(|p| p.bytes.clone()).collect()
    }
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }
    /// How many characters it has.
    pub fn len(&self) -> usize {
        self.parts.len()
    }
    pub fn position(&self) -> usize {
        self.at
    }

    pub fn insert(&mut self, text: &[u8]) {
        for (c, bytes) in units(text) {
            let is_mark = bytes.len() > 1 && wcwidth(c) == 0;
            match self.at.checked_sub(1).map(|i| &mut self.parts[i]) {
                Some(before) if is_mark => {
                    let whole = [&before.bytes, bytes].concat();
                    *before = Part::new(&whole);
                }
                _ => {
                    self.parts.insert(self.at, Part::new(bytes));
                    self.at += 1;
                }
            }
        }
    }
    /// A byte from the keyboard. A character is inserted when its last byte comes, and only if
    /// there is room for all of its bytes.
    pub fn type_byte(&mut self, byte: u8, room: usize) {
        if let Some(text) = whole(&mut self.begun, byte).filter(|text| text.len() <= room) {
            self.insert(&text);
        }
    }

    pub fn left(&mut self) {
        self.at = self.at.saturating_sub(1);
    }
    pub fn right(&mut self) {
        self.at = (self.at + 1).min(self.parts.len());
    }
    pub fn home(&mut self) {
        self.at = 0;
    }
    pub fn end(&mut self) {
        self.at = self.parts.len();
    }
    /// Take the character before the cursor, and say whether there was one.
    pub fn backspace(&mut self) -> bool {
        if self.at == 0 {
            return false;
        }
        self.at -= 1;
        self.parts.remove(self.at);
        true
    }
    pub fn delete(&mut self) -> bool {
        if self.at == self.parts.len() {
            return false;
        }
        self.parts.remove(self.at);
        true
    }
    pub fn clear(&mut self) {
        self.parts.clear();
        self.at = 0;
    }
    pub fn cut_end(&mut self) {
        self.parts.truncate(self.at);
    }
    pub fn cut_start(&mut self) {
        self.parts.drain(..self.at);
        self.at = 0;
    }

    /// The columns of each character, where one that is hidden has as many as `mark`.
    pub fn columns(&self, mark: Option<&str>) -> impl Iterator<Item = usize> + '_ {
        let hidden = mark.map(width);
        self.parts.iter().scan(0, move |at, part| {
            let columns = match (hidden, self.tab) {
                (Some(hidden), _) => hidden,
                (None, Some(tab)) if part.bytes == b"\t" => tab - *at % tab,
                _ => part.columns,
            };
            *at += columns;
            Some(columns)
        })
    }
    /// The column of the cursor, counted from the start of the text.
    pub fn cursor_column(&self, mark: Option<&str>) -> usize {
        self.columns(mark).take(self.at).sum()
    }
    /// The text from a character on, as far as it fits. A mark stands for each character of a
    /// password.
    pub fn shown(&self, first: usize, columns: usize, mark: Option<&str>) -> String {
        let (mut text, mut used) = (String::new(), 0);
        for (part, wide) in self.parts.iter().zip(self.columns(mark)).skip(first) {
            let shown = mark.unwrap_or(&part.shown);
            used += wide;
            if used > columns {
                break;
            }
            text.push_str(shown);
            // What a tab has more than its blank.
            text.extend(std::iter::repeat_n(' ', wide - width(shown)));
        }
        text
    }
}

/// Collect the bytes of a character. A byte that can be no part of one stands for itself.
pub fn whole(begun: &mut Vec<u8>, byte: u8) -> Option<Vec<u8>> {
    begun.push(byte);
    let is_begun = Charset::of_locale() == Charset::Utf8
        && std::str::from_utf8(begun).is_err_and(|e| e.error_len().is_none());
    (!is_begun).then(|| std::mem::take(begun))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_that_are_no_text_come_back() {
        let mut field = Field::new(b"a\xffb\t\x07");
        assert_eq!(field.shown(0, 99, None), "aM-^?b ^G".replace("M-^?", "~?"));
        field.left();
        field.type_byte(b'x', 1);
        field.type_byte(b'y', 0);
        assert_eq!(field.bytes(), b"a\xffb\tx\x07");
        assert_eq!(field.shown(0, 99, Some("*")), "******");
        field.home();
        field.right();
        assert!(field.delete());
        assert_eq!(
            (field.bytes(), field.cursor_column(None)),
            (b"ab\tx\x07".to_vec(), 1)
        );
    }
}
