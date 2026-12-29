//! Numbers and strings as they stand in a conversation, read with every length checked, and written.
use std::fmt;

/// What was wrong, and at which byte of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub at: usize,
    pub what: String,
}
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "byte {}: {}", self.at, self.what)
    }
}
impl std::error::Error for Fault {}
pub type Result<T> = std::result::Result<T, Fault>;

/// N as the conversation counts. A longer name, list, or value never gets this far: it is refused where it is
/// read or found.
pub fn number(n: impl TryInto<i32>) -> i32 {
    n.try_into().ok().expect("a count of more than 31 bits")
}

/// Where the numbers come from: bytes that are there, or a conversation that goes on.
pub trait Source {
    /// How many bytes were taken so far.
    fn at(&self) -> usize;
    /// The next N bytes, however long they take to come.
    fn take(&mut self, n: usize) -> Result<&[u8]>;
    fn fault<T>(&self, what: impl Into<String>) -> Result<T> {
        Err(Fault { at: self.at(), what: what.into() })
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }
    /// Refuse N of WHAT if it is over MOST.
    fn at_most(&self, n: usize, most: usize, what: &str) -> Result<usize> {
        if n > most {
            return self.fault(format!("{n} {what}, and at most {most} make sense"));
        }
        Ok(n)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }
    fn short(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    fn int(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.array()?))
    }
    /// A length or a count, which cannot be negative.
    fn count(&mut self) -> Result<usize> {
        let at = self.at();
        let n = self.int()?;
        usize::try_from(n).map_err(|_| Fault {
            at,
            what: format!("a length of {n}"),
        })
    }
    /// The long number of protocols below 30: 4 bytes, or ff ff ff ff and 8 bytes.
    fn long(&mut self) -> Result<i64> {
        match self.int()? {
            -1 => Ok(i64::from_le_bytes(self.array()?)),
            n => Ok(i64::from(n)),
        }
    }
    /// The number of a varying length of protocol 30 and up. LEAST is the bytes that it has at least.
    /// The ones at the top of the first byte say how many bytes come on top of those, and the bits
    /// below them are the highest of the number. The other bytes have the lowest first.
    fn var(&mut self, least: usize) -> Result<i64> {
        let first = self.byte()?;
        let more = first.leading_ones() as usize;
        let size = least - 1 + more;
        if size > 8 {
            return self.fault(format!("a number that begins with {first:02x}"));
        }
        let mut bytes = [0; 8];
        bytes[..size].copy_from_slice(self.take(size)?);
        let high = first & (0x7f_u8 >> more.min(7));
        if size < 8 {
            bytes[size] = high;
        } else if high != 0 {
            return self.fault("a number of more than 64 bits");
        }
        Ok(i64::from_le_bytes(bytes))
    }
    /// The same for a number of 32 bits.
    fn varint(&mut self) -> Result<i32> {
        let at = self.at();
        // Four more bytes are all that 32 bits need.
        match u32::try_from(self.var(1)?) {
            Ok(n) => Ok(n.cast_signed()),
            Err(_) => Err(Fault { at, what: "a number of more than 32 bits".into() }),
        }
    }
    /// The next of numbers that grow, told by how much more it is than LAST, and at most MOST. 0 ends them.
    fn step(&mut self, last: usize, most: usize) -> Result<Option<usize>> {
        let step = self.var_count()?;
        match last.checked_add(step) {
            _ if step == 0 => Ok(None),
            Some(n) if n <= most => Ok(Some(n)),
            _ => self.fault(format!("number {last} and {step} more, of {most}")),
        }
    }
    fn var_count(&mut self) -> Result<usize> {
        let at = self.at();
        let n = self.varint()?;
        usize::try_from(n).map_err(|_| Fault {
            at,
            what: format!("a length of {n}"),
        })
    }
    /// A string of up to 32,767 bytes after its length: one byte, or two if the first has the top bit set.
    fn string(&mut self) -> Result<&[u8]> {
        let first = usize::from(self.byte()?);
        let size = match first & 0x80 {
            0 => first,
            _ => (first & 0x7f) << 8 | usize::from(self.byte()?),
        };
        self.take(size)
    }
}

pub struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}
impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }
    pub fn at(&self) -> usize {
        self.at
    }
    pub fn left(&self) -> usize {
        self.data.len() - self.at
    }
    pub fn rest(&self) -> &'a [u8] {
        &self.data[self.at..]
    }
    pub fn fault<T>(&self, what: impl Into<String>) -> Result<T> {
        Err(Fault {
            at: self.at,
            what: what.into(),
        })
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.left() {
            let left = self.left();
            return self.fault(format!("{n} bytes were announced, and {left} are left"));
        }
        let taken = &self.data[self.at..self.at + n];
        self.at += n;
        Ok(taken)
    }
}
impl Source for Reader<'_> {
    fn at(&self) -> usize {
        self.at
    }
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        Reader::take(self, n)
    }
}

/// Puts numbers behind one another.
#[derive(Default)]
pub struct Writer(pub Vec<u8>);
impl Writer {
    pub fn byte(&mut self, n: u8) {
        self.0.push(n);
    }
    pub fn bytes(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
    pub fn short(&mut self, n: u16) {
        self.bytes(&n.to_le_bytes());
    }
    pub fn int(&mut self, n: i32) {
        self.bytes(&n.to_le_bytes());
    }
    pub fn long(&mut self, n: i64) {
        match i32::try_from(n) {
            Ok(n) if n >= 0 => self.int(n),
            _ => {
                self.int(-1);
                self.bytes(&n.to_le_bytes());
            }
        }
    }
    pub fn var(&mut self, n: i64, least: usize) {
        let bytes = n.to_le_bytes();
        let mut size = 8 - n.leading_zeros() as usize / 8;
        size = size.max(least);
        // The highest byte moves into the first one if the marks leave room for it.
        let more = size - least;
        let room = 0x7f_u8 >> more.min(7);
        let (more, size, high) = if bytes[size - 1] <= room {
            (more, size - 1, bytes[size - 1])
        } else {
            (more + 1, size, 0)
        };
        let marks = if more >= 8 { 0xff } else { !(0xff_u8 >> more) };
        self.byte(marks | high);
        self.bytes(&bytes[..size]);
    }
    pub fn varint(&mut self, n: i32) {
        self.var(i64::from(n as u32), 1);
    }
    /// A string of up to 32,767 bytes.
    pub fn string(&mut self, text: &[u8]) {
        let size = u16::try_from(text.len()).ok().filter(|size| *size < 0x8000).expect("a string of over 32,767 bytes");
        let [high, low] = size.to_be_bytes();
        if size > 0x7f {
            self.byte(0x80 | high);
        }
        self.byte(low);
        self.bytes(text);
    }
    /// How many bytes TEXT has, in one byte, and TEXT.
    pub fn short_string(&mut self, text: &[u8]) {
        self.byte(u8::try_from(text.len()).expect("a string of over 255 bytes"));
        self.bytes(text);
    }
}

/// The index of a file, or one of the negative numbers that stand in its place.
pub const DONE: i32 = -1;
pub const NO_MORE_LISTS: i32 = -2;
pub const DELETED: i32 = -3;
/// The list of folder number N is announced by this less N.
pub const LIST_OF: i32 = -101;

/// Indexes are told apart from the one before, from protocol 30 on.
#[derive(Clone)]
pub struct Indexes {
    old: bool,
    above: i32,
    below: i32,
}
impl Indexes {
    pub fn new(protocol: i32) -> Self {
        Self {
            old: protocol < 30,
            above: -1,
            below: 1,
        }
    }
    pub fn read(&mut self, r: &mut impl Source) -> Result<i32> {
        if self.old {
            return r.int();
        }
        let mut first = r.byte()?;
        if first == 0 {
            return Ok(DONE);
        }
        let negative = first == 0xff;
        if negative {
            first = r.byte()?;
        }
        let last = if negative {
            &mut self.below
        } else {
            &mut self.above
        };
        let n = if first == 0xfe {
            let [a, b] = r.array()?;
            if a & 0x80 != 0 {
                let [c, d] = r.array()?;
                i32::from_le_bytes([b, c, d, a & 0x7f])
            } else {
                last.wrapping_add(i32::from(u16::from_be_bytes([a, b])))
            }
        } else {
            last.wrapping_add(i32::from(first))
        };
        *last = n;
        if n < 0 {
            return r.fault(format!("the index {n}"));
        }
        Ok(if negative { -n } else { n })
    }
    pub fn write(&mut self, w: &mut Writer, n: i32) {
        if self.old {
            return w.int(n);
        }
        if n == DONE {
            return w.byte(0);
        }
        let (last, n) = if n < 0 {
            w.byte(0xff);
            (&mut self.below, -n)
        } else {
            (&mut self.above, n)
        };
        let step = n.wrapping_sub(*last);
        *last = n;
        let [low, high, ..] = step.to_le_bytes();
        match step {
            1..=0xfd => w.byte(low),
            0 | 0xfe..=0x7fff => w.bytes(&[0xfe, high, low]),
            _ => {
                let [a, b, c, d] = n.to_le_bytes();
                w.bytes(&[0xfe, d | 0x80, a, b, c]);
            }
        }
    }
}
