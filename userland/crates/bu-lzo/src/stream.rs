//! One compressed block. Rules S1 to S7 of docs/lzop-format.md.
use crate::{Error, Work};

pub(crate) const NEAR: usize = 2048;
pub(crate) const MIDDLE: usize = 16384;
/// The longest distance any instruction can name (S5).
pub const WINDOW: usize = 49151;

struct Input<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Input<'a> {
    fn byte(&mut self) -> Result<usize, Error> {
        let b = *self.bytes.get(self.at).ok_or(Error::Data)?;
        self.at += 1;
        Ok(usize::from(b))
    }

    /// S2. A byte of 0 adds 255, and the first other byte ends the count.
    fn extended(&mut self, base: usize, work: &mut Work) -> Result<usize, Error> {
        let mut n = base;
        loop {
            work.charge()?;
            match self.byte()? {
                0 => n += 255,
                b => return Ok(n + b),
            }
        }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let part = self.bytes[self.at..].get(..n).ok_or(Error::Data)?;
        self.at += n;
        Ok(part)
    }
}

struct Output<'a> {
    bytes: &'a mut [u8],
    at: usize,
}

impl Output<'_> {
    fn literals(&mut self, part: &[u8]) -> Result<(), Error> {
        let room = &mut self.bytes[self.at..];
        room.get_mut(..part.len())
            .ok_or(Error::Data)?
            .copy_from_slice(part);
        self.at += part.len();
        Ok(())
    }

    /// The source may overlap the bytes being written (S3).
    fn copy(&mut self, distance: usize, n: usize) -> Result<(), Error> {
        if distance > self.at || n > self.bytes.len() - self.at {
            return Err(Error::Data);
        }
        let from = self.at - distance;
        let end = self.at + n;
        // Each pass doubles the repeated prefix.
        while self.at < end {
            let part = (self.at - from).min(end - self.at);
            self.bytes.copy_within(from..from + part, self.at);
            self.at += part;
        }
        Ok(())
    }
}

/// Fill `plain` exactly, or fail. A failure can leave part of it written.
pub fn decompress(packed: &[u8], plain: &mut [u8], work: &mut Work) -> Result<(), Error> {
    let mut input = Input {
        bytes: packed,
        at: 0,
    };
    let mut out = Output {
        bytes: plain,
        at: 0,
    };
    // Literals since the last copy. Four stands for a whole run (S6).
    let mut state = 0;
    if let Some(first @ 18..) = packed.first().copied() {
        input.at = 1;
        let n = usize::from(first) - 17;
        out.literals(input.take(n)?)?;
        state = n.min(4);
    }
    loop {
        work.charge()?;
        let op = input.byte()?;
        let trailing = if op >= 0x40 {
            let high = input.byte()?;
            out.copy(1 + (op >> 2 & 7) + (high << 3), (op >> 5) + 1)?;
            op & 3
        } else if op >= 0x10 {
            let (middle, bits) = (op >= 0x20, if op >= 0x20 { 31 } else { 7 });
            let n = match op & bits {
                0 => input.extended(bits + 2, work)?,
                n => n + 2,
            };
            let word = input.byte()? | input.byte()? << 8;
            let distance = if middle {
                1 + (word >> 2)
            } else {
                MIDDLE + ((op & 8) << 11) + (word >> 2)
            };
            if !middle && distance == MIDDLE {
                // S7. The length and the two low bits have no meaning here.
                let complete = input.at == packed.len() && out.at == out.bytes.len();
                return complete.then_some(()).ok_or(Error::Data);
            }
            out.copy(distance, n)?;
            word & 3
        } else if state == 0 {
            let n = match op {
                0 => input.extended(18, work)?,
                n => n + 3,
            };
            out.literals(input.take(n)?)?;
            state = 4;
            continue;
        } else {
            let far = (op >> 2) + (input.byte()? << 2);
            if state == 4 {
                out.copy(NEAR + 1 + far, 3)?;
            } else {
                out.copy(1 + far, 2)?;
            }
            op & 3
        };
        out.literals(input.take(trailing)?)?;
        state = trailing;
    }
}
