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
        if bu_bytes::find_byte(&self.flags, EMPTY).is_some() {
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
    /// The texts that `{a,b}` stands for, as csh(1) has them: `{a}` is `a`, and `{}` and a brace
    /// without an end stay as they are. None if there are more than `most`.
    pub fn braces(&self, most: usize) -> Option<Vec<Self>> {
        let mut open = vec![(self.clone(), 0)];
        let mut found = Vec::new();
        while let Some((text, from)) = open.pop() {
            let Some((start, cuts)) = text.brace(from) else {
                found.push(text);
                continue;
            };
            let end = cuts.last().map_or(start, |end| end + 1);
            let starts = [start].into_iter().chain(cuts.iter().copied());
            let parts: Vec<_> = starts.zip(cuts.iter().copied()).collect();
            for (from, to) in parts.into_iter().rev() {
                let mut one = text.range(0..start);
                for part in [from + 1..to, end..text.bytes.len()] {
                    one.bytes.extend_from_slice(&text.bytes[part.clone()]);
                    one.flags.extend_from_slice(&text.flags[part]);
                }
                open.push((one, start));
            }
            if open.len() + found.len() > most {
                return None;
            }
        }
        Some(found)
    }
    /// The first brace that has an end, and where its commas and that end are.
    fn brace(&self, from: usize) -> Option<(usize, Vec<usize>)> {
        let mut open: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut first: Option<(usize, Vec<usize>)> = None;
        for at in from..self.bytes.len() {
            if self.is_quoted(at) {
                continue;
            }
            match self.bytes[at] {
                b'{' => open.push((at, Vec::new())),
                b',' => {
                    if let Some((_, cuts)) = open.last_mut() {
                        cuts.push(at);
                    }
                }
                b'}' => {
                    let Some((start, mut cuts)) = open.pop() else {
                        continue;
                    };
                    cuts.push(at);
                    if at > start + 1 && first.as_ref().is_none_or(|(first, _)| start < *first) {
                        first = Some((start, cuts));
                    }
                    if open.is_empty() && first.is_some() {
                        break;
                    }
                }
                _ => {}
            }
        }
        first
    }
}

#[test]
fn braces_stand_for_several_texts() {
    let made = |text: &str| {
        let found = Text::pattern(text.as_bytes()).braces(9)?;
        let found = found
            .iter()
            .map(|text| String::from_utf8(text.bytes.clone()).unwrap());
        Some(found.collect::<Vec<_>>().join(" "))
    };
    for (text, want) in [
        ("a{b,c}d", "abd acd"),
        ("{a,b}/{c,d*}", "a/c a/d* b/c b/d*"),
        ("a{b{c,d},e,}", "abc abd ae a"),
        ("{a}{}", "a{}"),
        ("{a,b", "{a,b"),
        ("{x{a,b}", "{xa {xb"),
        ("a\\{b,c}", "a{b,c}"),
        ("{a\\,b,c}", "a,b c"),
        ("", ""),
    ] {
        assert_eq!(made(text).as_deref(), Some(want), "{text}");
    }
    assert_eq!(made("{a,b}{a,b}{a,b}{a,b}"), None);
}
