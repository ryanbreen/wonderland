//! The attributes of netlink(7) messages: a type and a length before each value, padded to four
//! bytes. What is read here comes from outside, so every length is checked.

/// The attribute holds other attributes.
const NESTED: u16 = 0x8000;
/// What is left of the type without its flags.
const TYPE: u16 = 0x3fff;

/// Attributes on their way to the kernel.
#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn bytes(&mut self, kind: u16, value: &[u8]) {
        let length = u16::try_from(value.len() + 4).unwrap_or(u16::MAX);
        self.0.extend(length.to_ne_bytes());
        self.0.extend(kind.to_ne_bytes());
        self.0.extend(value);
        self.pad();
    }
    pub fn u8(&mut self, kind: u16, value: u8) {
        self.bytes(kind, &[value]);
    }
    /// Numbers are big-endian in the messages of nf_tables.
    pub fn u16(&mut self, kind: u16, value: u16) {
        self.bytes(kind, &value.to_be_bytes());
    }
    pub fn u32(&mut self, kind: u16, value: u32) {
        self.bytes(kind, &value.to_be_bytes());
    }
    pub fn u64(&mut self, kind: u16, value: u64) {
        self.bytes(kind, &value.to_be_bytes());
    }
    /// Text ends with a zero byte.
    pub fn text(&mut self, kind: u16, value: &str) {
        let mut bytes = value.as_bytes().to_vec();
        bytes.push(0);
        self.bytes(kind, &bytes);
    }
    /// An attribute that holds what `inside` writes.
    pub fn nest(&mut self, kind: u16, inside: impl FnOnce(&mut Self)) {
        let start = self.open(kind);
        inside(self);
        self.close(start);
    }
    pub fn open(&mut self, kind: u16) -> usize {
        let start = self.0.len();
        self.0.extend([0, 0]);
        self.0.extend((kind | NESTED).to_ne_bytes());
        start
    }
    pub fn close(&mut self, start: usize) {
        let length = u16::try_from(self.0.len() - start).unwrap_or(u16::MAX);
        self.0[start..start + 2].copy_from_slice(&length.to_ne_bytes());
    }
    fn pad(&mut self) {
        self.0.resize(self.0.len().next_multiple_of(4), 0);
    }
}

/// The attributes of a message from the kernel, each as its type and its value. It ends at the
/// first that does not fit.
#[derive(Clone, Copy)]
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Iterator for Reader<'a> {
    type Item = (u16, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let length = usize::from(u16::from_ne_bytes([*self.0.first()?, *self.0.get(1)?]));
        let kind = u16::from_ne_bytes([*self.0.get(2)?, *self.0.get(3)?]) & TYPE;
        let value = self.0.get(4..length)?;
        self.0 = self.0.get(length.next_multiple_of(4)..).unwrap_or(&[]);
        Some((kind, value))
    }
}

impl<'a> Reader<'a> {
    pub fn find(self, kind: u16) -> Option<&'a [u8]> {
        for (other, value) in self {
            if other == kind {
                return Some(value);
            }
        }
        None
    }
    pub fn u8(self, kind: u16) -> Option<u8> {
        self.find(kind)?.first().copied()
    }
    pub fn u16(self, kind: u16) -> Option<u16> {
        Some(u16::from_be_bytes(self.find(kind)?.try_into().ok()?))
    }
    pub fn u32(self, kind: u16) -> Option<u32> {
        be32(self.find(kind)?)
    }
    pub fn u64(self, kind: u16) -> Option<u64> {
        Some(u64::from_be_bytes(self.find(kind)?.try_into().ok()?))
    }
    pub fn text(self, kind: u16) -> Option<String> {
        self.find(kind).map(text)
    }
    pub fn nest(self, kind: u16) -> Option<Self> {
        self.find(kind).map(Reader)
    }
}

pub fn be32(value: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(value.try_into().ok()?))
}

/// Text up to its zero byte.
pub fn text(value: &[u8]) -> String {
    let end = value.iter().position(|b| *b == 0).unwrap_or(value.len());
    String::from_utf8_lossy(&value[..end]).into_owned()
}

/// One netlink(7) message: its type, its flags, its number, and what follows its header.
pub struct Message<'a> {
    pub kind: u16,
    pub flags: u16,
    pub sequence: u32,
    pub body: &'a [u8],
}

/// The messages of a datagram, up to the first that does not fit.
pub struct Messages<'a>(pub &'a [u8]);

impl<'a> Iterator for Messages<'a> {
    type Item = Message<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        let head = self.0.get(..16)?;
        let word = |at: usize| u32::from_ne_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let length = word(0) as usize;
        let body = self.0.get(16..length)?;
        self.0 = self.0.get(length.next_multiple_of(4)..).unwrap_or(&[]);
        Some(Message {
            kind: u16::from_ne_bytes([head[4], head[5]]),
            flags: u16::from_ne_bytes([head[6], head[7]]),
            sequence: word(8),
            body,
        })
    }
}

/// A message for the kernel: its header, and the family that nfnetlink's own header has.
pub fn message(kind: u16, flags: u16, sequence: u32, family: u8, resource: u16, body: &[u8]) -> Vec<u8> {
    let length = u32::try_from(20 + body.len()).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(length as usize);
    out.extend(length.to_ne_bytes());
    out.extend(kind.to_ne_bytes());
    out.extend(flags.to_ne_bytes());
    out.extend(sequence.to_ne_bytes());
    out.extend([0; 4]);
    out.extend([family, 0]);
    out.extend(resource.to_be_bytes());
    out.extend(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_length_ends_the_attributes() {
        let mut w = Writer::default();
        w.u32(1, 7);
        w.nest(2, |w| w.text(1, "x"));
        let whole = w.0;
        assert_eq!(Reader(&whole).u32(1), Some(7));
        assert_eq!(Reader(&whole).nest(2).unwrap().text(1).as_deref(), Some("x"));
        for cut in 0..whole.len() {
            let _ = Reader(&whole[..cut]).map(|a| a.1.len()).sum::<usize>();
        }
        for at in 0..whole.len() {
            for byte in [0, 1, 3, 4, 5, 0x7f, 0xff] {
                let mut bent = whole.clone();
                bent[at] = byte;
                for (_, value) in Reader(&bent) {
                    let _ = Reader(value).count();
                }
                let _ = Messages(&bent).count();
            }
        }
    }
}
