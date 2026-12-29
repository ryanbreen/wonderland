//! Frames: a little-endian number of 32 bits, whose low 24 are the length and whose high 8 are 7 and
//! the kind, and the bytes.
use crate::wire::{Fault, Reader, Result, Source, Writer};

pub mod kind {
    /// A frame of data without any byte only says that the side is still there.
    pub const DATA: u8 = 0;
    /// Text for the user, on standard error and on standard output.
    pub const ERROR: u8 = 1;
    pub const INFO: u8 = 2;
    /// Text of a daemon for standard error: why it refuses what it was asked for.
    pub const REFUSED: u8 = 3;
    /// Text for standard error too, such as that --max-delete was reached.
    pub const WARNING: u8 = 4;
    /// An error number of the sender, as at the end of a list.
    pub const IO_ERROR: u8 = 22;
    /// A daemon's timeout in seconds (protocol 31 and up).
    pub const TIMEOUT: u8 = 33;
    /// The side ends with this exit status.
    pub const EXIT: u8 = 86;
    /// The file is there, and --remove-source-files can remove its source.
    pub const SUCCESS: u8 = 100;
    /// A name that was deleted. A folder's ends in NUL.
    pub const DELETED: u8 = 101;
    /// The sender cannot send this file.
    pub const NOT_SENT: u8 = 102;
}

/// A message that came between the data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Where its frame begins in what the side wrote, and where it stands in the data.
    pub at: usize,
    pub within: usize,
    pub kind: u8,
    pub bytes: Vec<u8>,
}

/// The data of all frames, and the messages.
#[derive(Debug, Clone, Default)]
pub struct Frames {
    pub data: Vec<u8>,
    pub messages: Vec<Message>,
    /// For each frame of data, where its first byte is in the data and in what the side wrote.
    pub places: Vec<(usize, usize)>,
}
impl Frames {
    /// Take BYTES, which begin at byte FROM of what the side wrote, apart.
    pub fn read(bytes: &[u8], from: usize, framed: bool) -> Result<Self> {
        let mut it = Self::default();
        if framed {
            it.more(bytes, from, usize::MAX)?;
        } else {
            it.raw(bytes, from);
        }
        Ok(it)
    }
    /// Take BYTES as data without frames.
    pub fn raw(&mut self, bytes: &[u8], from: usize) {
        self.places.push((self.data.len(), from));
        self.data.extend_from_slice(bytes);
    }
    /// Take frames until there are ENOUGH bytes of data. Gives how many bytes the frames are.
    pub fn more(&mut self, bytes: &[u8], from: usize, enough: usize) -> Result<usize> {
        let it = self;
        let mut r = Reader::new(bytes);
        let place = |fault: Fault| Fault { at: fault.at + from, ..fault };
        while r.left() > 0 && it.data.len() < enough {
            let at = r.at() + from;
            let [a, b, c, kind] = r.array().map_err(place)?;
            let Some(kind) = kind.checked_sub(7) else {
                return Err(Fault { at, what: format!("a frame that begins with {kind:02x}{c:02x}{b:02x}{a:02x}") });
            };
            let payload = r.take(usize::from(a) | usize::from(b) << 8 | usize::from(c) << 16).map_err(place)?;
            if kind == kind::DATA && !payload.is_empty() {
                it.places.push((it.data.len(), at + 4));
                it.data.extend_from_slice(payload);
            } else {
                it.messages.push(Message { at, within: it.data.len(), kind, bytes: payload.to_vec() });
            }
        }
        Ok(r.at())
    }
    /// Where byte AT of the data is in what the side wrote.
    pub fn place(&self, at: usize) -> usize {
        let i = self.places.partition_point(|place| place.0 <= at);
        match i.checked_sub(1).and_then(|i| self.places.get(i)) {
            Some((data, raw)) => raw + at - data,
            None => at,
        }
    }
}

/// Put BYTES in frames of KIND.
pub fn write(w: &mut Writer, kind: u8, bytes: &[u8]) {
    for part in bytes.chunks(0x7fff) {
        let [low, high, ..] = part.len().to_le_bytes();
        w.bytes(&[low, high, 0, kind + 7]);
        w.bytes(part);
    }
}
