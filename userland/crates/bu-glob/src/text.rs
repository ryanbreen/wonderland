//! Text of which some bytes are quoted.
use std::ops::Range;

/// The byte is literal in a pattern.
pub const QUOTED: u8 = 1;
/// The byte came from an unquoted expansion, so it can separate fields.
pub const SPLIT: u8 = 2;
/// Not a byte of the result, but a quoted empty string, which keeps its field.
pub const EMPTY: u8 = 4;

#[derive(Clone, Default)]
pub struct Text {
    pub bytes: Vec<u8>,
    pub flags: Vec<u8>,
}

impl Text {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn flags(&self) -> &[u8] {
        &self.flags
    }
    pub fn is_quoted(&self, index: usize) -> bool {
        self.flags[index] & QUOTED != 0
    }
    /// Whether one of these bytes is there without a quote.
    pub fn is_special(&self, special: &[u8]) -> bool {
        let mut bytes = self.bytes.iter().zip(&self.flags);
        bytes.any(|(b, flags)| flags & QUOTED == 0 && special.contains(b))
    }
    /// Add text, which has no meaning in a pattern if it is `quoted`.
    pub fn add(&mut self, bytes: &[u8], quoted: bool) {
        self.extend(bytes, if quoted { QUOTED } else { 0 });
    }
    /// A pattern in which only a backslash quotes.
    pub fn pattern(text: &[u8]) -> Self {
        let mut own = Self::default();
        let mut quoted = false;
        for &b in text {
            if !quoted && b == b'\\' {
                quoted = true;
            } else {
                own.add(&[b], std::mem::take(&mut quoted));
            }
        }
        own
    }
    pub fn push(&mut self, byte: u8, flags: u8) {
        self.bytes.push(byte);
        self.flags.push(flags);
    }
    pub fn extend(&mut self, bytes: &[u8], flags: u8) {
        self.bytes.extend_from_slice(bytes);
        self.flags.resize(self.bytes.len(), flags);
    }
    pub fn mark_empty(&mut self) {
        self.push(0, EMPTY);
    }
    /// Quote removal.
    pub fn without_marks(mut self) -> Self {
        if self.flags.contains(&EMPTY) {
            let mut flags = self.flags.iter();
            self.bytes.retain(|_| flags.next() != Some(&EMPTY));
            self.flags.retain(|&f| f != EMPTY);
        }
        self
    }
    pub fn range(&self, range: Range<usize>) -> Self {
        Self {
            bytes: self.bytes[range.clone()].to_vec(),
            flags: self.flags[range].to_vec(),
        }
    }
}

