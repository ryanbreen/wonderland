//! The way to a card by the socket of pcscd(8).
//!
//! No document has the messages. These are the ones of version 4.5, found by looking at what goes
//! between a program and pcscd 2.3.3. Each begins with the length of its body and the number of a
//! command, and all numbers have 32 bits in the order of the processor. An answer is the body
//! alone, with the same fields, of which the last says what went wrong.
use super::{fault, Fault, Result, Way};
use std::{
    io::{ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

pub fn way(name: &str) -> Result<Box<dyn Way>> {
    Ok(Box::new(Connection::new(name)?))
}
/// The names of the readers that the service has.
pub fn readers() -> Vec<String> {
    let all = Socket::open().and_then(|mut own| own.readers());
    let all = all.unwrap_or_default().into_iter();
    all.map(|own| own.name).collect()
}

/// Whoever asks at the socket of pcscd(8).
struct Socket {
    stream: UnixStream,
    context: u32,
}
/// The commands.
const OPEN: u32 = 1;
const CONNECT: u32 = 4;
const RECONNECT: u32 = 5;
const DISCONNECT: u32 = 6;
const BEGIN: u32 = 7;
const TRANSMIT: u32 = 9;
const STATUS: u32 = 11;
const VERSION: u32 = 17;
const READERS: u32 = 18;
/// How many bytes the name of a reader has with the zeros behind it, and an entry of the list.
const NAME: usize = 128;
const ENTRY: usize = 184;
const ENTRIES: usize = 16;
/// The longest answer of a card, and its status.
const MOST: u32 = 65538;

/// An entry of the list: the name, a count, the state, who shares it, the card's answer to its
/// reset with its length, and the protocol.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    atr: Vec<u8>,
}
fn entry(raw: &[u8]) -> Option<Entry> {
    let (name, rest) = raw.split_at_checked(NAME)?;
    let end = name.iter().position(|b| *b == 0)?;
    let name = String::from_utf8_lossy(&name[..end]).into_owned();
    let size = number(rest, 12)? as usize;
    let atr = rest.get(12..45)?.get(..size).unwrap_or_default().to_vec();
    Some(Entry { name, atr }).filter(|own| !own.name.is_empty())
}
/// The number at this place, counted in numbers. The bytes of the answer to a reset lie among them.
fn number(raw: &[u8], at: usize) -> Option<u32> {
    let own = raw.get(at * 4..)?.first_chunk::<4>()?;
    Some(u32::from_ne_bytes(*own))
}
impl Socket {
    fn open() -> Result<Self> {
        const PLACES: [&str; 2] = ["/run/pcscd/pcscd.comm", "/var/run/pcscd/pcscd.comm"];
        let mut all = PLACES.iter().map(PathBuf::from);
        let stream = all.find_map(|own| UnixStream::connect(own).ok());
        Self::new(stream.ok_or(Fault::NoReader)?)
    }
    fn new(stream: UnixStream) -> Result<Self> {
        // A card that waits for a touch can take its time, and one with a new key of RSA as well.
        stream.set_read_timeout(Some(Duration::from_secs(120)))?;
        stream.set_write_timeout(Some(Duration::from_secs(20)))?;
        let mut own = Self { stream, context: 0 };
        own.ask(VERSION, &[4, 5, 0])?;
        /// For all users.
        const SYSTEM: u32 = 2;
        own.context = own.ask(OPEN, &[SYSTEM, 0, 0])?[1];
        Ok(own)
    }
    fn say(&mut self, command: u32, body: &[u8], more: &[u8]) -> Result<()> {
        let mut all = Vec::with_capacity(8 + body.len() + more.len());
        all.extend((body.len() as u32).to_ne_bytes());
        all.extend(command.to_ne_bytes());
        all.extend(body);
        all.extend(more);
        let done = self.stream.write_all(&all);
        bu_sys::wipe(&mut all);
        Ok(done?)
    }
    fn hear(&mut self, size: usize) -> Result<Vec<u8>> {
        let mut raw = vec![0; size];
        match self.stream.read_exact(&mut raw) {
            Ok(()) => Ok(raw),
            // It hangs up on a user who may not have a card.
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => {
                Err(Fault::Io(ErrorKind::PermissionDenied.into()))
            }
            Err(error) => Err(error.into()),
        }
    }
    /// A command whose answer has the same fields, the last of which is 0 when all is well.
    fn ask(&mut self, command: u32, fields: &[u32]) -> Result<Vec<u32>> {
        let body: Vec<u8> = fields.iter().flat_map(|own| own.to_ne_bytes()).collect();
        self.say(command, &body, &[])?;
        let raw = self.hear(body.len())?;
        let own = raw.as_chunks::<4>().0;
        let own: Vec<u32> = own.iter().map(|own| u32::from_ne_bytes(*own)).collect();
        match own.last() {
            Some(0) => Ok(own),
            Some(code) => Err(fault(*code)),
            None => Err(fault(0)),
        }
    }
    fn readers(&mut self) -> Result<Vec<Entry>> {
        self.say(READERS, &[], &[])?;
        let raw = self.hear(ENTRY * ENTRIES)?;
        Ok(raw
            .as_chunks::<ENTRY>()
            .0
            .iter()
            .filter_map(|own| entry(own))
            .collect())
    }
}

/// A card at the socket.
struct Connection {
    socket: Socket,
    name: String,
    card: Option<u32>,
    protocol: u32,
    mode: u32,
}
/// What another program may do meanwhile.
const ALONE: u32 = 1;
const TOGETHER: u32 = 2;
/// Both T=0, which is 1, and T=1, which is 2.
const ANY: u32 = 3;
const RESET: u32 = 1;
impl Connection {
    fn new(name: &str) -> Result<Self> {
        Ok(Self {
            socket: Socket::open()?,
            name: name.into(),
            card: None,
            protocol: 0,
            mode: ALONE,
        })
    }
    fn join(&mut self, mode: u32) -> Result<()> {
        let mut body = self.socket.context.to_ne_bytes().to_vec();
        body.extend(self.name.as_bytes().iter().take(NAME - 1));
        body.resize(4 + NAME, 0);
        for own in [mode, ANY, 0, 0, 0] {
            body.extend(own.to_ne_bytes());
        }
        self.socket.say(CONNECT, &body, &[])?;
        let raw = self.socket.hear(body.len())?;
        // The answer begins with the context and the name, too.
        let own = |at: usize| number(&raw, 1 + NAME / 4 + at).unwrap_or(u32::MAX);
        match own(4) {
            0 => {
                (self.card, self.protocol, self.mode) = (Some(own(2)), own(3), mode);
                Ok(())
            }
            code => Err(fault(code)),
        }
    }
    fn card(&self) -> Result<u32> {
        self.card.ok_or(Fault::Gone)
    }
}
impl Way for Connection {
    fn connect(&mut self) -> Result<()> {
        if self.card.is_some() {
            return Ok(());
        }
        match self.join(ALONE) {
            Err(Fault::Busy) => {}
            done => return done,
        }
        // Whoever shares it has to wait then, for as long as this program has it.
        self.join(TOGETHER)?;
        let patience =
            |own: &Socket, time: u64| own.stream.set_read_timeout(Some(Duration::from_secs(time)));
        patience(&self.socket, 5)?;
        let done = self.socket.ask(BEGIN, &[self.card()?, 0]);
        patience(&self.socket, 120)?;
        match done {
            Ok(_) => Ok(()),
            Err(Fault::Io(error)) if error.kind() != ErrorKind::PermissionDenied => {
                // Its answer can still come, and would be taken for another one.
                self.card = None;
                self.socket = Socket::open()?;
                Err(Fault::Busy)
            }
            Err(why) => Err(why),
        }
    }
    fn reset(&mut self) -> Result<()> {
        let card = self.card()?;
        let own = self
            .socket
            .ask(RECONNECT, &[card, self.mode, ANY, RESET, 0, 0])?;
        self.protocol = own[4];
        Ok(())
    }
    fn answer(&mut self) -> Result<Vec<u8>> {
        let card = self.card()?;
        self.socket.ask(STATUS, &[card, 0])?;
        let mut all = self.socket.readers()?.into_iter();
        let own = all.find(|own| own.name == self.name);
        Ok(own.ok_or(Fault::NoReader)?.atr)
    }
    fn has_blocks(&self) -> bool {
        self.protocol == 2
    }
    fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>> {
        /// The size of what a caller says of the protocol, which does not come along.
        const HEAD: u32 = 16;
        let size = command.len() as u32;
        let fields = [self.card()?, self.protocol, HEAD, size, ANY, HEAD, MOST, 0];
        let body: Vec<u8> = fields.iter().flat_map(|own| own.to_ne_bytes()).collect();
        self.socket.say(TRANSMIT, &body, command)?;
        let raw = self.socket.hear(body.len())?;
        let own = |at: usize| number(&raw, at).unwrap_or(u32::MAX);
        match (own(7), own(6)) {
            (0, size @ ..=MOST) => self.socket.hear(size as usize),
            (0, _) => Err(Fault::Broken("the service says too much")),
            (code, _) => Err(fault(code)),
        }
    }
    fn leave(&mut self) {
        if let Some(card) = self.card.take() {
            let _ = self.socket.ask(DISCONNECT, &[card, RESET, 0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{Service, SHARED},
        *,
    };
    use crate::command::Link;
    use std::net::Shutdown;

    const ATR: &[u8] = b"\x3b\x8a\x81\x31\xfe\x45\x00\x31\x84\x73\xc0\x01\xe0\x05\x90\x00\xf3";

    fn put(out: &mut Vec<u8>, all: &[u32]) {
        out.extend(all.iter().flat_map(|own| own.to_ne_bytes()));
    }
    /// What pcscd(8) says to a program that connects with a card and sends a command, where another
    /// program shares the card already.
    fn answers() -> Vec<u8> {
        let mut out = Vec::new();
        put(&mut out, &[4, 5, 0]);
        put(&mut out, &[2, 77, 0]);
        for code in [SHARED, 0] {
            put(&mut out, &[77]);
            out.extend(b"Reader 00");
            out.resize(out.len() + NAME - 9, 0);
            put(&mut out, &[2, ANY, 88, 2, code]);
        }
        put(&mut out, &[88, 0]);
        put(&mut out, &[88, 2, ANY, RESET, 2, 0]);
        put(&mut out, &[88, 0]);
        let end = out.len() + ENTRY * ENTRIES;
        for name in [b"Reader 01", b"Reader 00"] {
            out.extend(name);
            out.resize(out.len() + NAME - 9, 0);
            put(&mut out, &[1, 0x34, 0]);
            out.extend(ATR);
            out.resize(out.len() + 36 - ATR.len(), 0);
            put(&mut out, &[ATR.len() as u32, 2]);
        }
        out.resize(end, 0);
        put(&mut out, &[88, 2, 16, 5, ANY, 16, 6, 0]);
        out.extend(b"data\x90\x00");
        out
    }
    fn whole(raw: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        let (own, mut service) = UnixStream::pair()?;
        // What has no room there is not said.
        service.set_nonblocking(true)?;
        let _ = service.write_all(raw);
        service.shutdown(Shutdown::Write)?;
        let mut link = Service(Box::new(Connection {
            socket: Socket::new(own)?,
            name: "Reader 00".into(),
            card: None,
            protocol: 0,
            mode: ALONE,
        }));
        let atr = link.start()?;
        let done = link.exchange(&[0, 0xca, 0, 0x6e, 0])?;
        Ok((atr.raw, done))
    }
    #[test]
    fn a_card_that_another_program_shares() {
        let (atr, done) = whole(&answers()).unwrap();
        assert_eq!((&atr[..], &done[..]), (ATR, &b"data\x90\x00"[..]));
    }
    #[test]
    fn damaged() {
        bu_damage::run("bu-card-pcsc", 20_000, 1 << 20, &[answers()], |raw| {
            let _ = whole(raw);
        });
    }
}
