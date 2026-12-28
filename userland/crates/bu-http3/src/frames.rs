//! The frames of a request or of a reply (RFC 9114 section 4.1).
use crate::{
    code, ensure, qpack, Buffer, Fault, CANCEL_PUSH, DATA, GOAWAY, HEADERS, MAX_PUSH_ID,
    PRIORITY_UPDATE, PUSH_PROMISE, SETTINGS,
};
use bu_http::fields::Field;

/// Frames in a row that do not move the message along.
pub(crate) const IDLE: usize = 1000;

/// What a message has next.
pub(crate) enum Piece<'a> {
    Fields(Vec<Field>),
    Data(&'a [u8]),
}
#[derive(Default)]
pub(crate) struct Frames {
    pub input: Buffer,
    /// The frame that is open, and the bytes that are left of it.
    open: Option<(u64, u64)>,
    /// A header that waits for entries of the table.
    block: Option<Vec<u8>>,
    /// The header came, which only the caller knows from an interim one, and so did the fields
    /// behind the body.
    pub headed: bool,
    pub trailed: bool,
    /// The bytes of the last header.
    pub size: usize,
    idle: usize,
}
impl Frames {
    /// Whether a header waits for the table. What follows it stays with the connection, whose
    /// limits then hold the other side back.
    pub fn waits(&self) -> bool {
        self.block.is_some()
    }
    /// Whether all of the input was taken, up to the end of a frame.
    pub fn is_whole(&self) -> bool {
        self.open.is_none() && self.block.is_none() && self.input.rest().is_empty()
    }
    /// The message goes on.
    pub fn moves(&mut self) {
        self.idle = 0;
    }
    /// The next piece, if it is here. A header may have `most` bytes.
    pub fn next(
        &mut self,
        id: u64,
        qpack: &mut qpack::Decoder,
        most: u64,
    ) -> Result<Option<Piece<'_>>, Fault> {
        loop {
            if let Some(block) = &self.block {
                let Some(fields) = qpack.decode(id, block)? else {
                    return Ok(None);
                };
                self.block = None;
                self.trailed = self.headed;
                return Ok(Some(Piece::Fields(fields)));
            }
            let Some((kind, left)) = self.open else {
                let Some((kind, size)) = self.input.head() else {
                    return Ok(None);
                };
                self.begin(kind, size, most)?;
                self.open = Some((kind, size));
                continue;
            };
            let here = self.input.rest().len() as u64;
            if kind == HEADERS && here < left {
                return Ok(None);
            }
            let count = here.min(left) as usize;
            let start = self.input.at;
            self.input.at += count;
            let left = left - count as u64;
            self.open = (left > 0).then_some((kind, left));
            let own = start..start + count;
            if kind == HEADERS {
                self.size = count;
                self.block = Some(self.input.bytes[own].to_vec());
            } else if kind == DATA && count > 0 {
                self.idle = 0;
                return Ok(Some(Piece::Data(&self.input.bytes[own])));
            } else if left > 0 {
                return Ok(None);
            }
        }
    }
    /// Check the start of a frame.
    fn begin(&mut self, kind: u64, size: u64, most: u64) -> Result<(), Fault> {
        self.idle += 1;
        let fits = self.idle <= IDLE;
        ensure(fits, code::EXCESSIVE, "too many frames without content")?;
        match kind {
            DATA => {
                let fits = self.headed && !self.trailed;
                ensure(fits, code::FRAME_UNEXPECTED, "a body out of place")
            }
            HEADERS => {
                let fits = !self.trailed;
                ensure(fits, code::FRAME_UNEXPECTED, "a header out of place")?;
                ensure(size <= most, code::EXCESSIVE, "too large header")
            }
            PUSH_PROMISE => ensure(false, code::ID, "a pushed reply"),
            CANCEL_PUSH | SETTINGS | GOAWAY | MAX_PUSH_ID | 2 | 6 | 8 | 9 => {
                ensure(false, code::FRAME_UNEXPECTED, "a frame in the wrong stream")
            }
            _ if PRIORITY_UPDATE.contains(&kind) => {
                ensure(false, code::FRAME_UNEXPECTED, "a frame in the wrong stream")
            }
            // Section 9: unknown kinds mean nothing.
            _ => Ok(()),
        }
    }
}
