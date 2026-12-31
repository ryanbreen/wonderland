//! What a card says about itself after a reset (section 4 of book 1 of EMV 2000, for ISO 7816-3).
use super::{Fault, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// Single bytes, and data one way at a time.
    Characters,
    Blocks,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Atr {
    pub raw: Vec<u8>,
    pub protocol: Protocol,
    /// The speeds that the card could have, and the extra time between two bytes to it.
    pub speed: u8,
    pub guard: u8,
    /// The most data of a block to the card, and how long it may be silent.
    pub room: u8,
    pub waits: u8,
    history: usize,
}
impl Atr {
    pub fn read(raw: &[u8]) -> Result<Self> {
        const SHORT: Fault = Fault::Broken("the card's answer to the reset is cut off");
        /// The longest one that there is.
        const LONGEST: usize = 33;
        let (first, rest) = raw.split_first_chunk::<2>().ok_or(SHORT)?;
        if raw.len() > LONGEST {
            return Err(Fault::Broken("the card's answer to the reset is too long"));
        }
        let mut rest = rest.iter().copied();
        let mut own = Self {
            raw: raw.to_vec(),
            protocol: Protocol::Characters,
            speed: 0x11,
            guard: 0,
            room: 32,
            waits: 0x4d,
            history: 0,
        };
        let (mut follow, mut kind) = (first[1] >> 4, 0);
        let mut checked = false;
        // Each round has up to four bytes, and the last of these says what the next one has.
        for round in 1.. {
            let mut next = |bit: u8| match follow >> bit & 1 {
                0 => Ok(None),
                _ => rest.next().ok_or(SHORT).map(Some),
            };
            let [a, b, c, d] = [next(0)?, next(1)?, next(2)?, next(3)?];
            match round {
                1 => {
                    own.speed = a.unwrap_or(own.speed);
                    own.guard = c.unwrap_or(0);
                }
                // From the third one on, they belong to the protocol that the round before names.
                2 => {}
                _ if kind == 1 => {
                    own.room = a.filter(|a| (1..255).contains(a)).unwrap_or(own.room);
                    own.waits = b.unwrap_or(own.waits);
                    if c.is_some_and(|c| c & 1 == 1) {
                        return Err(Fault::Unsupported);
                    }
                }
                _ => {}
            }
            let Some(d) = d else {
                break;
            };
            if round > 8 {
                return Err(Fault::Broken("the card's answer to the reset has no end"));
            }
            (follow, kind) = (d >> 4, d & 15);
            if round == 1 {
                own.protocol = match kind {
                    0 => Protocol::Characters,
                    1 => Protocol::Blocks,
                    _ => return Err(Fault::Unsupported),
                };
            }
            checked |= kind != 0;
        }
        own.history = usize::from(first[1] & 15);
        let left = rest.len();
        if left < own.history + usize::from(checked) {
            return Err(SHORT);
        }
        let sum = raw[1..].iter().fold(0, |all, b| all ^ b);
        if checked && left == own.history + 1 && sum != 0 {
            return Err(Fault::Broken("the card's answer to the reset is damaged"));
        }
        Ok(own)
    }
    /// The bytes about the card itself.
    pub fn history(&self) -> &[u8] {
        let checked = self.raw.len() - self.start() > self.history;
        let end = self.raw.len() - usize::from(checked);
        &self.raw[end.saturating_sub(self.history)..end]
    }
    /// Where the bytes about the card begin.
    fn start(&self) -> usize {
        let mut at = 1;
        let mut head = self.raw[1];
        loop {
            at += (head >> 4).count_ones() as usize;
            if head & 0x80 == 0 {
                return at + 1;
            }
            head = self.raw[at];
        }
    }
}

#[test]
fn answers_to_a_reset() {
    let history = [0, 0x31, 0x84, 0x73, 0xc0, 1, 0xe0, 5, 0x90, 0];
    let mut raw = vec![0x3b, 0x8a, 0x81, 0x31, 0xfe, 0x45];
    raw.extend(history);
    raw.push(raw[1..].iter().fold(0, |all, b| all ^ b));
    let own = Atr::read(&raw).unwrap();
    assert_eq!(own.protocol, Protocol::Blocks);
    assert_eq!((own.room, own.waits, own.speed), (0xfe, 0x45, 0x11));
    assert_eq!(own.history(), history);
    raw[8] ^= 1;
    assert!(matches!(Atr::read(&raw), Err(Fault::Broken(_))));
    let plain = [&[0x3b, 10][..], &history].concat();
    let own = Atr::read(&plain).unwrap();
    assert_eq!(own.protocol, Protocol::Characters);
    assert_eq!(own.history(), history);
    assert!(Atr::read(&plain[..11]).is_err());
    assert!(Atr::read(&[0x3b]).is_err());
    assert!(Atr::read(&[0x3b; 34]).is_err());
}
