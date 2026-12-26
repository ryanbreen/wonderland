//! The text of a security context: a user, a role, a type, and often a range.
pub const USER: usize = 0;
pub const ROLE: usize = 1;
pub const TYPE: usize = 2;
pub const RANGE: usize = 3;

pub struct Context {
    parts: [Vec<u8>; 3],
    range: Option<Vec<u8>>,
}

/// Whether a part may hold this text. Only a range has colons and spaces.
fn valid(index: usize, text: &[u8]) -> bool {
    text.iter().all(|c| match c {
        b'\t' | b'\n' | b'\r' => false,
        b' ' | b':' => index == RANGE,
        _ => true,
    })
}

impl Context {
    pub fn parse(text: &[u8]) -> Option<Self> {
        let mut parts = text.splitn(4, |&c| c == b':').enumerate();
        let mut next = || match parts.next() {
            Some((index, part)) => valid(index, part).then(|| Some(part.to_vec())),
            None => Some(None),
        };
        let mut result = Self { parts: [next()??, next()??, next()??], range: next()? };
        // The colon of an empty range is not kept.
        result.range = result.range.filter(|r| !r.is_empty());
        Some(result)
    }

    /// Change a part, and say whether it may be this.
    pub fn set(&mut self, index: usize, text: &[u8]) -> bool {
        let text_valid = valid(index, text);
        match self.parts.get_mut(index) {
            _ if !text_valid => (),
            Some(part) => *part = text.to_vec(),
            None => self.range = Some(text.to_vec()),
        }
        text_valid
    }

    pub fn text(&self) -> Vec<u8> {
        let parts = self.parts.iter().chain(&self.range).map(Vec::as_slice);
        parts.collect::<Vec<_>>().join(&b':')
    }
}
