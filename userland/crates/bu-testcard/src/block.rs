//! The card's side of the block protocol T=1, by section 5.2.4 of book 1 of EMV 2000, which
//! describes that of ISO 7816-3, and of the character protocol T=0 as a reader passes it on.
use super::Card;

/// The most data of a block to the card, as its answer to a reset says.
const ROOM: usize = 254;
const MORE: u8 = 0x20;

pub struct Block {
    /// The number of the next block with data from the other side, and of the next one to it.
    expects: u8,
    sends: u8,
    command: Vec<u8>,
    answer: Vec<u8>,
    /// What went out last, for one who did not get it.
    last: Vec<u8>,
    /// The most data of a block to the other side.
    size: usize,
    /// Whether each command takes longer than the card may be silent, and an answer that waits.
    pub slow: bool,
    waiting: bool,
    /// Whether some blocks come out wrong, and how many went out.
    pub noisy: bool,
    count: usize,
}
impl Block {
    pub fn new() -> Self {
        Self {
            expects: 0,
            sends: 0,
            command: Vec::new(),
            answer: Vec::new(),
            last: Vec::new(),
            size: 32,
            slow: false,
            waiting: false,
            noisy: false,
            count: 0,
        }
    }
    pub fn reset(&mut self) {
        let (slow, noisy) = (self.slow, self.noisy);
        *self = Self::new();
        (self.slow, self.noisy) = (slow, noisy);
    }
    /// The block that answers this one.
    pub fn take(&mut self, raw: &[u8], card: &mut Card) -> Vec<u8> {
        let out = self.next(raw, card);
        self.last.clone_from(&out);
        self.count += 1;
        let mut out = out;
        if self.noisy && self.count % 3 == 0 {
            let last = out.len() - 1;
            out[last] ^= 1;
        }
        out
    }
    fn next(&mut self, raw: &[u8], card: &mut Card) -> Vec<u8> {
        let sum = raw.iter().fold(0, |all, b| all ^ b);
        let right = raw.len() >= 4 && raw.len() == 4 + usize::from(raw[2]) && sum == 0;
        if !right || raw[0] != 0 {
            return frame(0x80 | self.expects << 4 | 1, &[]);
        }
        let data = &raw[3..raw.len() - 1];
        match raw[1] {
            // Data, with a number and a bit for more.
            head if head & 0x80 == 0 => {
                if head >> 6 & 1 != self.expects || data.len() > ROOM {
                    return frame(0x80 | self.expects << 4 | 2, &[]);
                }
                self.expects ^= 1;
                self.command.extend(data);
                if head & MORE != 0 {
                    return frame(0x80 | self.expects << 4, &[]);
                }
                self.answer = card.answer(&std::mem::take(&mut self.command));
                if self.slow {
                    self.waiting = true;
                    return frame(0xc3, &[2]);
                }
                self.part()
            }
            // The other side is ready for the block of this number.
            head if head & 0x40 == 0 => {
                if head >> 4 & 1 == self.sends && !self.answer.is_empty() {
                    return self.part();
                }
                self.last.clone()
            }
            0xc0 => {
                self.reset();
                frame(0xe0, &[])
            }
            0xc1 if data.len() == 1 && data[0] >= 16 => {
                self.size = usize::from(data[0]);
                frame(0xe1, data)
            }
            0xe3 if self.waiting && data == [2] => {
                self.waiting = false;
                self.part()
            }
            _ => frame(0x80 | self.expects << 4 | 2, &[]),
        }
    }
    fn part(&mut self) -> Vec<u8> {
        let end = self.answer.len().min(self.size);
        let rest = self.answer.split_off(end);
        let own = std::mem::replace(&mut self.answer, rest);
        let more = if self.answer.is_empty() { 0 } else { MORE };
        let head = self.sends << 6 | more;
        self.sends ^= 1;
        frame(head, &own)
    }
}
fn frame(head: u8, data: &[u8]) -> Vec<u8> {
    let mut out = [&[0, head, data.len() as u8], data].concat();
    out.push(out.iter().fold(0, |all, b| all ^ b));
    out
}

/// The answer of T=0 (sections 5.2.3 and 5.3.1.1 there): the reader gives five bytes and the data
/// of a command, and data go one way only.
pub fn plain(raw: &[u8], card: &mut Card, waits: &mut Vec<u8>) -> Vec<u8> {
    const AGAIN: u8 = 0xc0;
    let status = |own: u16| own.to_be_bytes().to_vec();
    let Some((head, data)) = raw.split_first_chunk::<5>() else {
        return status(super::LENGTH);
    };
    let room = |own: u8| if own == 0 { 256 } else { usize::from(own) };
    if head[1] == AGAIN && data.is_empty() && !waits.is_empty() {
        let size = room(head[4]);
        // Without the exact length, the card says it.
        if waits.len() - 2 < size {
            return vec![0x6c, (waits.len() - 2) as u8];
        }
        let mut out: Vec<u8> = waits.drain(..size).collect();
        if waits.len() == 2 {
            out.append(waits);
        } else {
            out.extend([0x61, (waits.len() - 2).min(256) as u8]);
        }
        return out;
    }
    waits.clear();
    if data.is_empty() && head[4] != 0 && [0x20, 0xda].contains(&head[1]) {
        return status(super::LENGTH);
    }
    let mut own = card.answer(raw);
    if own.len() == 2 {
        return own;
    }
    if data.is_empty() {
        // The command asked for data: all that fits, or the length that would be right.
        let size = own.len() - 2;
        if size == room(head[4]) {
            return own;
        }
        // It runs again with that length. This is no command that changes anything, but what waits
        // for the other one is there only once.
        if head[1] == AGAIN {
            waits.append(&mut own);
        }
        return vec![0x6c, size as u8];
    }
    let size = own.len() - 2;
    waits.append(&mut own);
    vec![0x61, size as u8]
}
