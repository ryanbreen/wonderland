//! The text that an input still has to give, in one piece.

/// How much room to leave in front, for the text that macros give.
const ROOM: usize = 4096;

/// The high bit of each byte of WORD that equals BYTE.
pub fn equal(word: u64, byte: u8) -> u64 {
    const LOW: u64 = 0x7f7f_7f7f_7f7f_7f7f;
    let differ = word ^ u64::from_ne_bytes([byte; 8]);
    !(((differ & LOW) + LOW) | differ | LOW)
}

#[derive(Default)]
pub struct Pending {
    data: Vec<u8>,
    start: usize,
}

impl Pending {
    pub fn text(&self) -> &[u8] {
        &self.data[self.start..]
    }
    pub fn skip(&mut self, n: usize) {
        self.start += n;
    }
    /// Put text in front. The room there grows with what is left, so that many
    /// short pieces do not each move all of it.
    pub fn prepend(&mut self, text: &[u8]) {
        if text.len() > self.start {
            let rest = self.data.len() - self.start;
            let room = ROOM + text.len() + rest;
            let mut data = vec![0; room + rest];
            data[room..].copy_from_slice(self.text());
            (self.data, self.start) = (data, room);
        }
        self.start -= text.len();
        self.data[self.start..][..text.len()].copy_from_slice(text);
    }
    /// Add what was read at the end, over what was scanned when that is long.
    pub fn append(&mut self, text: &[u8]) {
        let rest = self.data.len() - self.start;
        if self.start > ROOM + rest {
            self.data.copy_within(self.start.., ROOM);
            self.data.truncate(ROOM + rest);
            self.start = ROOM;
        }
        self.data.extend(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_bytes_are_marked() {
        let word = u64::from_le_bytes(*b"a\0[\xdb\x80[Z\\");
        assert_eq!(equal(word, b'['), 0x0000_8000_0080_0000);
        assert_eq!(equal(word, 0), 0x8000);
    }

    #[test]
    fn text_goes_in_front_and_behind() {
        let (mut p, mut model) = (Pending::default(), Vec::new());
        for n in 0..2000usize {
            let piece = vec![n as u8; n % 97 * 60];
            if n % 3 == 0 {
                p.append(&piece);
                model.extend(&piece);
            } else {
                p.prepend(&piece[..n % 97]);
                model.splice(..0, piece[..n % 97].iter().copied());
            }
            let gone = model.len().min(n % 89 * 25);
            p.skip(gone);
            model.drain(..gone);
            assert!(p.text() == model);
        }
    }
}
