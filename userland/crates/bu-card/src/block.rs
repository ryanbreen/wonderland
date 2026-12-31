//! The protocols that a reader does not speak itself: blocks (T=1, section 5.2.4 of book 1 of EMV
//! 2000), and how commands go without them (T=0, sections 5.2.3 and 5.3.1 there).
use super::{Fault, Result};

/// What sends some bytes to the card, and gets others back. The number is by how much more time
/// than usual the card may take.
pub type Wire<'a> = &'a mut dyn FnMut(&[u8], u8) -> Result<Vec<u8>>;

const MORE: u8 = 0x20;
/// The most data of a block to us.
const ROOM: u8 = 254;
/// The most data of an answer: the longest one of ISO 7816-4, and its status.
pub const MOST: usize = 65536 + 2;

const BROKEN: Fault = Fault::Broken("the card breaks the rules of its protocol");
const NOISE: Fault = Fault::Broken("the card's answers are damaged again and again");

fn frame(head: u8, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 4);
    out.extend([0, head, data.len() as u8]);
    out.extend(data);
    out.push(out.iter().fold(0, |all, b| all ^ b));
    out
}
/// The head and the data of a block, if nothing happened to it on its way.
fn read(raw: &[u8]) -> Option<(u8, &[u8])> {
    let sum = raw.iter().fold(0, |all, b| all ^ b);
    let right = raw.len() >= 4 && raw.len() == 4 + usize::from(raw[2]) && sum == 0;
    right.then(|| (raw[1], &raw[3..raw.len() - 1]))
}

/// The state of a card that speaks in blocks.
pub struct Blocks {
    /// The number of our next block, and of the card's.
    sends: u8,
    expects: u8,
    /// The most data of a block to the card.
    room: usize,
}
impl Blocks {
    pub fn new(room: u8) -> Self {
        Self {
            sends: 0,
            expects: 0,
            room: room.into(),
        }
    }
    /// Tell the card how long its blocks may be. One that does not know this keeps to 32 bytes.
    pub fn begin(&mut self, wire: Wire) -> Result<()> {
        for _ in 0..3 {
            let raw = wire(&frame(0xc1, &[ROOM]), 1)?;
            if read(&raw) == Some((0xe1, &[ROOM])) {
                return Ok(());
            }
        }
        Ok(())
    }
    /// Send one block, and get the next one that is about data or about what we sent. The card may
    /// ask for something in between.
    fn trade(&mut self, first: Vec<u8>, wire: Wire) -> Result<(u8, Vec<u8>)> {
        let mut out = first;
        let (mut faults, mut wait) = (0, 1);
        // A card asks for more time every second or so, and has minutes for the longest work.
        for _ in 0..4096 {
            let raw = wire(&out, wait);
            bu_sys::wipe(&mut out);
            let raw = raw?;
            wait = 1;
            match read(&raw) {
                Some((head @ 0..=0x7f, data)) if head >> 6 & 1 == self.expects => {
                    self.expects ^= 1;
                    return Ok((head, data.to_vec()));
                }
                Some((head @ 0x80..=0xbf, [])) => return Ok((head, Vec::new())),
                Some((0xc3, data @ [more])) => {
                    wait = (*more).max(1);
                    out = frame(0xe3, data);
                }
                Some((0xc1, data @ [room])) if (1..255).contains(room) => {
                    self.room = usize::from(*room);
                    out = frame(0xe1, data);
                }
                Some((0xc2, [])) => return Err(Fault::Broken("the card gave up")),
                _ => {
                    faults += 1;
                    if faults > 5 {
                        return Err(NOISE);
                    }
                    out = frame(0x80 | self.expects << 4 | 1, &[]);
                }
            }
        }
        Err(BROKEN)
    }
    /// One command, and its answer.
    pub fn exchange(&mut self, command: &[u8], wire: Wire) -> Result<Vec<u8>> {
        let mut parts = command.chunks(self.room);
        let mut left = command.len();
        let mut part = parts.next().ok_or(BROKEN)?;
        let mut faults = 0;
        let mut out = Vec::new();
        let (mut head, mut data) = loop {
            left -= part.len();
            let more = if left > 0 { MORE } else { 0 };
            let (head, data) = self.trade(frame(self.sends << 6 | more, part), wire)?;
            if head & 0x80 == 0 {
                // Only the last block has data for an answer.
                if left > 0 {
                    return Err(BROKEN);
                }
                self.sends ^= 1;
                break (head, data);
            }
            if head >> 4 & 1 == self.sends {
                // It did not get this one.
                left += part.len();
                faults += 1;
                if faults > 5 {
                    return Err(NOISE);
                }
                continue;
            }
            self.sends ^= 1;
            faults = 0;
            part = parts.next().ok_or(BROKEN)?;
        };
        loop {
            out.extend(&data);
            bu_sys::wipe(&mut data);
            if head & MORE == 0 {
                return Ok(out);
            }
            if out.len() > MOST {
                return Err(Fault::Broken("the card's answer has no end"));
            }
            (head, data) = self.trade(frame(0x80 | self.expects << 4, &[]), wire)?;
            if head & 0x80 != 0 {
                return Err(BROKEN);
            }
        }
    }
}

/// One short command without blocks: what comes back wants its length in a second command, and
/// a command with data gets its answer by another one.
pub fn characters(command: &[u8], wire: Wire) -> Result<Vec<u8>> {
    let mut out = match command {
        // A command of four bytes gets a length of nothing.
        [_, _, _, _] => [command, &[0]].concat(),
        [_, _, _, _, _] => command.to_vec(),
        [_, _, _, _, size, rest @ ..] if rest.len() == usize::from(*size) => command.to_vec(),
        // How much the answer has at most is no part of it here.
        [_, _, _, _, size, rest @ .., _] if rest.len() == usize::from(*size) => {
            command[..command.len() - 1].to_vec()
        }
        _ => return Err(Fault::Unsupported),
    };
    let raw = wire(&out, 1);
    let answer = match raw?[..] {
        // The length that would be right.
        [0x6c, right] if command.len() == 5 => {
            out[4] = right;
            wire(&out, 1)
        }
        ref own => Ok(own.to_vec()),
    };
    bu_sys::wipe(&mut out);
    answer
}
