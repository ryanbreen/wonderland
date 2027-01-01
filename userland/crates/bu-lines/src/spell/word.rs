//! A word as it was typed, and without its case.
use super::list::{fold, is_letter};
use bu_bytes::ByteSlice;
use std::ops::Range;

/// Where a character ends: in the text that the word is from, in the word as it was typed, and
/// in the one without case. No two of these have to be the same: `ẞ` has a byte more than `ß`,
/// and a byte that is no part of a character stands for one that has more.
#[derive(Clone, Copy, Default)]
struct End {
    text: usize,
    typed: usize,
    low: usize,
}

/// Its places are characters, which both forms have as many of. The bytes of one form say
/// nothing of the other.
#[derive(Default)]
pub(super) struct Word {
    typed: String,
    low: String,
    ends: Vec<End>,
}

impl Word {
    pub fn of(typed: &str) -> Self {
        Self::read(typed.as_bytes(), usize::MAX)
    }
    /// The first characters of a text.
    pub fn read(text: &[u8], most: usize) -> Self {
        let mut word = Self::default();
        for (at, unit) in text.unit_indices().take(most) {
            let c = unit.scalar().unwrap_or(char::REPLACEMENT_CHARACTER);
            word.push(c, at + unit.width());
        }
        word
    }
    pub fn clear(&mut self) {
        self.typed.clear();
        self.low.clear();
        self.ends.clear();
    }
    /// Add a character, and where it ends in the text that it is from.
    pub fn push(&mut self, c: char, text: usize) {
        self.typed.push(c);
        self.low.push(fold(c));
        self.ends.push(End {
            text,
            typed: self.typed.len(),
            low: self.low.len(),
        });
    }
    /// How many characters it has.
    pub fn len(&self) -> usize {
        self.ends.len()
    }
    /// Where its first characters end.
    fn end(&self, at: usize) -> End {
        at.checked_sub(1).map_or(End::default(), |at| self.ends[at])
    }
    /// The place in the text where its first characters end.
    pub fn text_end(&self, at: usize) -> usize {
        self.end(at).text
    }
    /// How many characters it has up to a place in the text, with the one that it is in.
    pub fn chars_to(&self, text: usize) -> usize {
        let before = self.ends.partition_point(|end| end.text < text);
        self.len().min(before + usize::from(text > 0))
    }
    pub fn typed(&self, part: Range<usize>) -> &str {
        &self.typed[self.end(part.start).typed..self.end(part.end).typed]
    }
    pub fn low(&self, part: Range<usize>) -> &str {
        &self.low[self.end(part.start).low..self.end(part.end).low]
    }
    pub fn is_letter(&self, at: usize) -> bool {
        at < self.len() && self.typed(at..at + 1).starts_with(is_letter)
    }
}
