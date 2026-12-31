//! A reader, by the "Specification for Integrated Circuit(s) Cards Interface Devices", revision
//! 1.1: the messages of its two bulk pipes, over a socket. Before the first message, the reader
//! sends its class descriptor, which a device on USB has among its other ones.
use super::{
    block::{plain, Block},
    Card,
};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    os::unix::net::UnixStream,
    sync::{Mutex, MutexGuard, PoisonError},
};

/// What a reader exchanges with the card for its host (section 5.1, dwFeatures).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Blocks, or the commands of T=0.
    Block,
    /// Commands with lengths of one byte, or of one and two bytes.
    Short,
    Long,
}
/// The length of a message's head, and the kinds of messages.
const HEAD: usize = 10;
const DATA: u8 = 0x80;
const STATUS: u8 = 0x81;
const PARAMETERS: u8 = 0x82;

/// The class descriptor of such a reader, which takes messages of so many bytes.
pub fn descriptor(level: Level, message: u32) -> Vec<u8> {
    let feature: u32 = match level {
        Level::Block => 0x0001_0000,
        Level::Short => 0x0002_0000,
        Level::Long => 0x0004_0000,
    };
    // It sets the voltage, the clock, and the speed by itself.
    let features = feature | 0x0000_00fe;
    let mut out = vec![0x36, 0x21, 0x10, 1, 0, 7];
    let numbers = [3, 4000, 4000];
    numbers
        .iter()
        .for_each(|own: &u32| out.extend(own.to_le_bytes()));
    out.push(0);
    [10752u32, 344_086]
        .iter()
        .for_each(|own| out.extend(own.to_le_bytes()));
    out.push(0);
    for own in [254, 0, 0, features, message] {
        out.extend(u32::to_le_bytes(own));
    }
    out.extend([0xff, 0xff, 0, 0, 0, 1]);
    out
}
/// The card, also after a panic of someone else who had it.
fn held(card: &Mutex<Card>) -> MutexGuard<'_, Card> {
    card.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Reader {
    level: Level,
    message: usize,
    /// Whether there is a card in it.
    pub full: bool,
    /// Whether it had none at the last message.
    empty: bool,
    pub block: Block,
    waits: Vec<u8>,
    on: bool,
    /// A command and an answer that take more than one message.
    command: Vec<u8>,
    answer: Vec<u8>,
}
impl Reader {
    pub fn new(level: Level, message: usize) -> Self {
        Self {
            level,
            message,
            full: true,
            empty: false,
            block: Block::new(),
            waits: Vec::new(),
            on: false,
            command: Vec::new(),
            answer: Vec::new(),
        }
    }
    pub fn slow(mut self, slow: bool, noisy: bool) -> Self {
        (self.block.slow, self.block.noisy) = (slow, noisy);
        self
    }
    /// Serve a host until it goes.
    pub fn serve(&mut self, mut host: UnixStream, card: &Mutex<Card>) -> io::Result<()> {
        host.write_all(&descriptor(self.level, self.message as u32))?;
        self.on = false;
        loop {
            let mut head = [0; HEAD];
            if host.read(&mut head[..1])? == 0 {
                return Ok(());
            }
            host.read_exact(&mut head[1..])?;
            let size = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
            if HEAD + size > self.message {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut data = vec![0; size];
            host.read_exact(&mut data)?;
            // It needs more time for some, and says so.
            if self.block.slow && head[0] == 0x6f {
                host.write_all(&self.message(&head, DATA, 0x80, 4, 0, &[]))?;
            }
            let out = self.answer(&head, &data, card);
            host.write_all(&out)?;
        }
    }
    fn message(
        &self,
        to: &[u8; HEAD],
        kind: u8,
        failed: u8,
        error: u8,
        last: u8,
        data: &[u8],
    ) -> Vec<u8> {
        let state = match (self.empty, self.on) {
            (true, _) => 2,
            (false, false) => 1,
            _ => 0,
        };
        let size = (data.len() as u32).to_le_bytes();
        let head = [to[5], to[6], failed | state, error, last];
        [&[kind], &size[..], &head, data].concat()
    }
    fn answer(&mut self, head: &[u8; HEAD], data: &[u8], card: &Mutex<Card>) -> Vec<u8> {
        const FAILED: u8 = 0x40;
        const MUTE: u8 = 0xfe;
        let kind = match head[0] {
            0x62 | 0x6f => DATA,
            0x61 | 0x6c => PARAMETERS,
            _ => STATUS,
        };
        let is_out = held(card).out;
        if is_out {
            self.on = false;
        }
        self.empty = is_out || !self.full;
        if head[5] != 0 {
            return self.message(head, kind, FAILED, 5, 0, &[]);
        }
        if head[0] != 0x65 && self.empty {
            return self.message(head, kind, FAILED, MUTE, 0, &[]);
        }
        match head[0] {
            0x62 => {
                let mut card = held(card);
                card.reset();
                self.block.reset();
                self.on = true;
                let own = card.hello();
                self.message(head, DATA, 0, 0, 0, &own)
            }
            0x63 => {
                held(card).reset();
                self.on = false;
                self.message(head, STATUS, 0, 0, 0, &[])
            }
            0x65 => self.message(head, STATUS, 0, 0, 0, &[]),
            0x61 | 0x6c => {
                let plain = held(card).plain;
                let own: &[u8] = if plain {
                    &[0x11, 0, 0, 10, 0]
                } else {
                    &[0x11, 0x10, 0, 0x45, 0, 0xfe, 0]
                };
                self.message(head, PARAMETERS, 0, 0, u8::from(!plain), own)
            }
            0x6f if !self.on => self.message(head, DATA, FAILED, MUTE, 0, &[]),
            0x6f => {
                let level = u16::from_le_bytes([head[8], head[9]]);
                self.exchange(head, level, data, card)
            }
            // Of an unknown message the first byte is what is wrong.
            _ => self.message(head, STATUS, FAILED, 0, 0, &[]),
        }
    }
    /// Section 6.1.4: a command can come in parts, and an answer goes in parts.
    fn exchange(
        &mut self,
        head: &[u8; HEAD],
        level: u16,
        data: &[u8],
        card: &Mutex<Card>,
    ) -> Vec<u8> {
        const MORE: u16 = 0x10;
        match self.level {
            Level::Block => {
                let mut card = held(card);
                let own = if card.plain {
                    plain(data, &mut card, &mut self.waits)
                } else {
                    self.block.take(data, &mut card)
                };
                return self.message(head, DATA, 0, 0, 0, &own);
            }
            Level::Short => {
                let own = held(card).answer(data);
                return self.message(head, DATA, 0, 0, 0, &own);
            }
            Level::Long => {}
        }
        if level != MORE {
            if level & 2 == 0 {
                self.command.clear();
            }
            self.command.extend(data);
            if level & 1 != 0 {
                return self.message(head, DATA, 0, 0, MORE as u8, &[]);
            }
            self.answer = held(card).answer(&std::mem::take(&mut self.command));
        }
        let end = self.answer.len().min(self.message - HEAD);
        let rest = self.answer.split_off(end);
        let own = std::mem::replace(&mut self.answer, rest);
        let last = match (level == MORE, self.answer.is_empty()) {
            (false, true) => 0,
            (false, false) => 1,
            (true, true) => 2,
            (true, false) => 3,
        };
        self.message(head, DATA, 0, 0, last, &own)
    }
}

/// Be a card for vpcd, the reader of a program that pcscd(8) can use: it asks with a length of two
/// bytes and as many bytes, of which one byte is a request of its own.
pub fn remote(mut host: TcpStream, card: &Mutex<Card>) -> io::Result<()> {
    loop {
        let mut size = [0; 2];
        if host.read(&mut size[..1])? == 0 {
            return Ok(());
        }
        host.read_exact(&mut size[1..])?;
        let mut data = vec![0; usize::from(u16::from_be_bytes(size))];
        host.read_exact(&mut data)?;
        let mut card = held(card);
        let out = match data[..] {
            [0..=2] => {
                card.reset();
                continue;
            }
            [4] => card.hello(),
            _ => card.answer(&data),
        };
        host.write_all(&[&(out.len() as u16).to_be_bytes()[..], &out].concat())?;
    }
}
