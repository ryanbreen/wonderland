//! Readers on USB, by the "Specification for Integrated Circuit(s) Cards Interface Devices",
//! revision 1.1. The sections are its own.
use super::{
    atr::{Atr, Protocol},
    block::{self, Blocks, MOST},
    command::Link,
    Fault, Result,
};
use std::{
    io,
    time::{Duration, Instant},
};

/// How long a reader may be silent. It says so when a card needs more time.
const SILENCE: Duration = Duration::from_secs(20);
/// How long a card may work on one command: a key of RSA takes some minutes on an old one.
const PATIENCE: Duration = Duration::from_secs(900);

/// The two bulk pipes of a reader.
pub trait Pipe: Send {
    fn send(&mut self, message: &mut [u8]) -> io::Result<()>;
    /// The next bytes, of which one message can take several calls. So many of them are missing. A
    /// device wants room for whole packets.
    fn receive(&mut self, room: &mut [u8], missing: usize, wait: Duration) -> io::Result<usize>;
    /// Forget what is left of an earlier exchange.
    fn drain(&mut self) {}
}

/// What a reader exchanges with us (section 5.1, dwFeatures).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Blocks,
    Short,
    Long,
}
/// The class descriptor of a reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub level: Level,
    /// The longest message in either direction.
    pub message: usize,
    volts: u8,
    features: u32,
}
impl Shape {
    pub const SIZE: usize = 0x36;
    pub fn read(raw: &[u8]) -> Option<Self> {
        let raw = raw.first_chunk::<{ Self::SIZE }>()?;
        if raw[..2] != [Self::SIZE as u8, 0x21] {
            return None;
        }
        let number =
            |at: usize| u32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
        let features = number(40);
        // A reader of single bytes has none of these.
        let level = match features >> 16 & 7 {
            1 => Level::Blocks,
            2 => Level::Short,
            4 => Level::Long,
            _ => return None,
        };
        Some(Self {
            level,
            message: (number(44) as usize).clamp(HEAD + 261, 1 << 17),
            volts: raw[5],
            features,
        })
    }
    fn has(self, feature: u32) -> bool {
        self.features & feature != 0
    }
}

const HEAD: usize = 10;
const DATA: u8 = 0x80;
const STATUS: u8 = 0x81;
const PARAMETERS: u8 = 0x82;
const BROKEN: Fault = Fault::Broken("the reader breaks the rules of its messages");

/// What a reader sent: its status, the byte behind that, and the data.
struct Message {
    /// Whether a card is there and has power, 0, or has none, 1, or is not there, 2.
    state: u8,
    chain: u8,
    data: Vec<u8>,
}
pub struct Ccid {
    pipe: Box<dyn Pipe>,
    shape: Shape,
    count: u8,
    protocol: Protocol,
    blocks: Blocks,
}
impl Ccid {
    pub fn new(mut pipe: Box<dyn Pipe>, shape: Shape) -> Self {
        pipe.drain();
        Self {
            pipe,
            shape,
            count: 0,
            protocol: Protocol::Characters,
            blocks: Blocks::new(32),
        }
    }
    /// One message, and what answers it.
    fn trade(&mut self, kind: u8, more: [u8; 3], data: &[u8], answer: u8) -> Result<Message> {
        let mut out = Vec::with_capacity(HEAD + data.len());
        out.push(kind);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend([0, self.count]);
        out.extend(more);
        out.extend(data);
        let sent = self.pipe.send(&mut out);
        // It can hold a PIN.
        bu_sys::wipe(&mut out);
        sent?;
        let own = self.count;
        self.count = self.count.wrapping_add(1);
        let since = Instant::now();
        let mut old = 0;
        while since.elapsed() < PATIENCE {
            let raw = self.message()?;
            let (head, rest) = raw.split_first_chunk::<HEAD>().ok_or(BROKEN)?;
            // The end of an exchange that someone left in the middle.
            if head[6] != own && old < 8 {
                old += 1;
                continue;
            }
            if head[0] != answer || head[5] != 0 || head[6] != own {
                return Err(BROKEN);
            }
            let state = head[7] & 3;
            match head[7] >> 6 {
                0 => {
                    return Ok(Message {
                        state,
                        chain: head[9],
                        data: rest.to_vec(),
                    })
                }
                // The card needs more time.
                2 => {}
                _ if state == 2 => return Err(Fault::Empty),
                // Section 6.2.6: the card is mute, or the slot has another command.
                _ => {
                    return Err(match head[8] {
                        0xfe => Fault::Broken("the card does not answer"),
                        0xe0 => Fault::Busy,
                        0xef => Fault::Untouched,
                        _ => Fault::Broken("the reader could not do it"),
                    })
                }
            }
        }
        Err(Fault::Broken("the card takes too long"))
    }
    /// The bytes of one message. Its head says how many there are.
    fn message(&mut self) -> Result<Vec<u8>> {
        let since = Instant::now();
        let mut out: Vec<u8> = Vec::new();
        let mut room = vec![0; self.shape.message.div_ceil(512) * 512];
        loop {
            let left = SILENCE.saturating_sub(since.elapsed());
            if left.is_zero() {
                return Err(io::Error::from(io::ErrorKind::TimedOut).into());
            }
            let missing = match out.first_chunk::<HEAD>() {
                Some(head) => {
                    let size = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
                    let whole = HEAD
                        .checked_add(size)
                        .filter(|own| *own <= self.shape.message);
                    let whole = whole.ok_or(BROKEN)?;
                    if out.len() >= whole {
                        out.truncate(whole);
                        break;
                    }
                    whole - out.len()
                }
                None => HEAD - out.len(),
            };
            let size = self.pipe.receive(&mut room, missing, left);
            let size = match size {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                size => size?,
            };
            out.extend(&room[..size]);
        }
        bu_sys::wipe(&mut room);
        Ok(out)
    }
    /// Give the card its power, and settle how to speak with it (sections 6.1.1 and 6.1.7).
    fn start(&mut self) -> Result<Atr> {
        const VOLTAGE: u32 = 8;
        const SPEED: u32 = 0x80;
        const SETS: u32 = 2 | 0x40 | 0x80;
        const SIZE: u32 = 0x400;
        let volts: &[u8] = if self.shape.has(VOLTAGE) {
            &[0]
        } else {
            &[1, 2, 3]
        };
        let mut last = Fault::Empty;
        let mut hello = None;
        for volt in volts {
            // The reader says which of the three it has.
            if *volt > 0 && self.shape.volts & 1 << (volt - 1) == 0 {
                continue;
            }
            match self.trade(0x62, [*volt, 0, 0], &[], DATA) {
                Ok(own) => {
                    hello = Some(own.data);
                    break;
                }
                Err(Fault::Empty) => return Err(Fault::Empty),
                Err(fault) => last = fault,
            }
            let _ = self.trade(0x63, [0; 3], &[], STATUS);
        }
        let atr = Atr::read(&hello.ok_or(last)?)?;
        self.protocol = atr.protocol;
        self.blocks = Blocks::new(atr.room);
        if self.shape.level == Level::Blocks || !self.shape.has(SETS) {
            let speed = if self.shape.has(SPEED) {
                atr.speed
            } else {
                0x11
            };
            let (kind, own) = match atr.protocol {
                Protocol::Characters => (0, vec![speed, 0, atr.guard, 10, 0]),
                Protocol::Blocks => (1, vec![speed, 0x10, atr.guard, atr.waits, 0, atr.room, 0]),
            };
            // A reader that has settled this by itself can refuse it.
            match self.trade(0x61, [kind, 0, 0], &own, PARAMETERS) {
                Ok(_) | Err(Fault::Broken(_)) => {}
                Err(fault) => return Err(fault),
            }
        }
        if self.shape.level == Level::Blocks && atr.protocol == Protocol::Blocks {
            if !self.shape.has(SIZE) {
                self.with_blocks(|blocks, wire| blocks.begin(wire))?;
            }
        }
        Ok(atr)
    }
    fn with_blocks<T>(
        &mut self,
        run: impl FnOnce(&mut Blocks, block::Wire) -> Result<T>,
    ) -> Result<T> {
        let mut blocks = std::mem::replace(&mut self.blocks, Blocks::new(32));
        let mut wire = |raw: &[u8], wait: u8| {
            let own = self.trade(0x6f, [wait, 0, 0], raw, DATA)?;
            Ok(own.data)
        };
        let result = run(&mut blocks, &mut wire);
        self.blocks = blocks;
        result
    }
    /// A command of any length for a reader that takes the longest ones, in parts of as much as it
    /// has room for (section 6.1.4).
    fn parts(&mut self, command: &[u8]) -> Result<Vec<u8>> {
        let room = self.shape.message - HEAD;
        let count = command.len().div_ceil(room);
        let mut answer = None;
        for (at, part) in command.chunks(room).enumerate() {
            let level = match (count, at) {
                (1, _) => 0,
                (_, 0) => 1,
                (_, at) if at + 1 == count => 2,
                _ => 3,
            };
            let own = self.trade(0x6f, [0, level, 0], part, DATA)?;
            // An empty answer asks for the next part.
            if at + 1 < count && (own.chain != 0x10 || !own.data.is_empty()) {
                return Err(BROKEN);
            }
            answer = Some(own);
        }
        let mut own = answer.ok_or(BROKEN)?;
        let mut out = std::mem::take(&mut own.data);
        // 1 begins an answer, 3 is in the middle, and 2 ends it.
        while let 1 | 3 = own.chain {
            if out.len() > MOST {
                return Err(BROKEN);
            }
            own = self.trade(0x6f, [0, 0x10, 0], &[], DATA)?;
            out.extend(&own.data);
        }
        Ok(out)
    }
}
impl Link for Ccid {
    fn start(&mut self) -> Result<Atr> {
        // Without this, some readers keep the state that another program left.
        if self.trade(0x63, [0; 3], &[], STATUS)?.state == 2 {
            return Err(Fault::Empty);
        }
        Ccid::start(self)
    }
    fn stop(&mut self) {
        let _ = self.trade(0x63, [0; 3], &[], STATUS);
    }
    fn holds(&mut self) -> Result<bool> {
        // A card that someone took out and put back has no power.
        Ok(self.trade(0x65, [0; 3], &[], STATUS)?.state == 0)
    }
    fn long(&self) -> bool {
        match self.shape.level {
            Level::Long => true,
            Level::Short => false,
            Level::Blocks => self.protocol == Protocol::Blocks,
        }
    }
    fn exchange(&mut self, command: &[u8]) -> Result<Vec<u8>> {
        match (self.shape.level, self.protocol) {
            (Level::Blocks, Protocol::Blocks) => {
                self.with_blocks(|blocks, wire| blocks.exchange(command, wire))
            }
            (Level::Blocks, Protocol::Characters) => {
                let mut wire = |raw: &[u8], _: u8| Ok(self.trade(0x6f, [0; 3], raw, DATA)?.data);
                block::characters(command, &mut wire)
            }
            _ => self.parts(command),
        }
    }
}
