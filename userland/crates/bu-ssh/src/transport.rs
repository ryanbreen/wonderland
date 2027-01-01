//! Packets and keys (RFC 4253): both sides agree on keys at the start and again
//! after a gigabyte (section 9), and with strict key exchange
//! (draft-ietf-sshm-strict-kex) no packet can be added or lost before the first
//! keys.
use super::{
    bound::OFFER,
    certificate::{plain, Certificate},
    cipher::{self, Cipher, MACS, MOST},
    groups::Groups,
    host::{self, Kind},
    kex::{self, Common, Lists, Secret, EXCHANGES, SIZES},
    link::later,
    log::{self, Level},
    serve::Signer,
    ticket::{self, Begin, Context, Guest, Judge, NO_KEY},
    windows::{Held, Windows, ALL, TOO_MUCH},
    wire::{names, Fields, Put},
    Error, Result, Stream,
};
use bu_flate::{Packer, Unpacker, Work};
use std::sync::{Arc, Mutex};

pub mod number {
    //! The numbers of the messages here.
    pub const DISCONNECT: u8 = 1;
    pub const IGNORE: u8 = 2;
    pub const UNIMPLEMENTED: u8 = 3;
    pub const DEBUG: u8 = 4;
    pub const SERVICE_REQUEST: u8 = 5;
    pub const SERVICE_ACCEPT: u8 = 6;
    pub const EXT_INFO: u8 = 7;
    pub const KEXINIT: u8 = 20;
    pub const NEWKEYS: u8 = 21;
    pub const KEX_INIT: u8 = 30;
    /// Those of RFC 4419, for a group that the server chooses.
    pub const GROUP: u8 = 31;
    pub const GROUP_INIT: u8 = 32;

    pub const GROUP_REQUEST: u8 = 34;
    /// A message with a string, and the answer with the same string. A capture of OpenSSH 10.0
    /// shows both.
    pub const PING: u8 = 192;
    pub const PONG: u8 = 193;
}
use number::*;

const VERSION: &[u8] = b"SSH-2.0-Wonderland";
/// The extension of a client that lets the server say again which signatures it takes, once it
/// knows the user. OpenSSH 10.0 shows it with -vvv, with its value 0.
const RETOLD: &[u8] = b"ext-info-in-auth@openssh.com";
/// The extension that names those signatures (RFC 8308 section 3.1).
pub(crate) const SIGNATURES: &[u8] = b"server-sig-algs";
/// The extension of a server that answers a ping, with its value 0. OpenSSH 10.0 shows it with -vvv.
pub(crate) const PINGS: &[u8] = b"ping@openssh.com";
/// The signs of strict key exchange, from a client and from a server. The names
/// with an address are what servers had before the draft.
const STRICT: [[&str; 2]; 2] = [
    ["kex-strict-c", "kex-strict-c-v00@openssh.com"],
    ["kex-strict-s", "kex-strict-s-v00@openssh.com"],
];
/// The signs of one that takes messages about extensions, in the same order.
const INFORMED: [&str; 2] = ["ext-info-c", "ext-info-s"];
/// When new keys are due (RFC 4253 section 9).
const KEYS_LAST: u64 = 1 << 30;
/// The same in packets, whatever the limit in bytes is. The nonce of ChaCha20 is the number of a
/// packet, which has 32 bits, and must not come again under the same keys.
const PACKETS_LAST: u32 = 1 << 31;
/// What waits at most before it goes out.
const FULL: usize = 256 * 1024;
/// What the other side can send beside the data of channels while we write, or wait for its lists: the
/// packets of new keys, windows, and requests.
const BESIDE: usize = 16 << 20;
/// What a byte of a channel can take when it is held: a message with only that byte has 10 bytes, and
/// its length is ahead of it.
const EACH: usize = 16;
/// What can wait to go out, in the form in which it goes, when one more answer to a ping comes to it.
/// Who asks that much and reads no answer wants the memory. Before the login it is only `ROOM`.
const ANSWERS: usize = 8 << 20;
/// What the answers to pings can take that wait for new keys.
const PONGS: usize = 256 << 10;
/// The room for what comes from the stream: a packet, and a part of what follows it.
const ROOM: usize = MOST + (64 << 10);

/// What a client asks for.
pub struct Offer {
    /// The kinds of host keys, the best one first.
    pub hosts: Vec<Kind>,
    /// The signatures of host keys, with certificates or without, the best one first. Any one
    /// here counts in place of the kinds.
    pub signatures: Vec<&'static str>,
    /// Whether to ask for compression, which a server need not have.
    pub packed: bool,
    /// The ways to compress, if so.
    pub(crate) packings: &'static [&'static str],
    pub exchanges: Vec<&'static str>,
    /// The exchanges that need a ticket, which come first when there is one: for a client what
    /// makes the first token, and for a server who takes it.
    pub ticketed: Vec<&'static str>,
    pub begin: Option<Begin>,
    pub(crate) judge: Option<Judge>,
    pub ciphers: Vec<&'static str>,
    pub macs: Vec<&'static str>,
    /// The bytes after which new keys are due.
    pub limit: u64,
    /// What follows the name of this side when it greets the other one.
    pub addendum: Vec<u8>,
}
impl Default for Offer {
    fn default() -> Self {
        Self {
            hosts: Kind::ALL.to_vec(),
            signatures: Vec::new(),
            packed: false,
            packings: &["zlib@openssh.com", "zlib", "none"],
            exchanges: EXCHANGES.to_vec(),
            ticketed: Vec::new(),
            begin: None,
            judge: None,
            ciphers: cipher::ciphers(),
            macs: MACS.to_vec(),
            limit: KEYS_LAST,
            addendum: Vec::new(),
        }
    }
}

/// Compression (section 6.2). The kind with an address begins after the login.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Packed {
    No,
    Late,
    Now,
}
impl Packed {
    fn named(name: &str) -> Self {
        match name {
            "zlib" => Self::Now,
            "zlib@openssh.com" => Self::Late,
            _ => Self::No,
        }
    }
}

pub(crate) struct Transport<S> {
    pub(crate) stream: S,
    /// What came from the stream, and the part of it that no one has read.
    room: Vec<u8>,
    from: usize,
    to: usize,
    /// What is to go out.
    pub(crate) out: Vec<u8>,
    /// The part of it that is out already.
    pub(crate) gone: usize,
    sends: Cipher,
    gets: Cipher,
    packs: Option<Packer>,
    unpacks: Option<Unpacker>,
    packed: [Packed; 2],
    /// Whether the user is logged in.
    inside: bool,
    strict: bool,
    /// The names that both sides gave themselves: the client, then the server.
    pub(crate) versions: [Vec<u8>; 2],
    /// The hash of the first exchange.
    pub(crate) session: Vec<u8>,
    pub(crate) offer: Offer,
    pub(crate) host: Vec<u8>,
    /// What the host signed the first exchange with.
    pub(crate) proof: Vec<u8>,
    /// What the ticket of the first exchange came to, for a login: here at the client, and here at
    /// the server, which also keeps who came with a later one.
    pub(crate) context: Option<Context>,
    pub(crate) first: Option<Box<Guest>>,
    pub(crate) guest: Option<Box<Guest>>,
    /// Whether the server takes a login that names its key.
    pub(crate) bound: bool,
    /// Whether it answers a ping.
    pub(crate) pings: bool,
    /// The answers to pings that came while this side waits for new keys, when nothing but the
    /// exchange may go out.
    pongs: Held,
    exchanging: bool,
    /// The keys of the host on the side of a server.
    pub(crate) own: Vec<Own>,
    pub(crate) all: Vec<Signer>,
    pub(crate) groups: Option<Arc<Mutex<Groups>>>,
    /// Whether this is that side.
    pub(crate) serves: bool,
    /// Whether the other side takes messages about extensions (RFC 8308 section 2.1).
    pub(crate) informed: bool,
    /// Whether the client takes one in the middle of the login too.
    pub(crate) retold: bool,
    /// What the other side may still send of the data of channels.
    windows: Windows,
    /// What came while this side was waiting for new keys, or for its output to go out.
    held: Held,
    /// The packet behind all that is held, if this layer has to act on it.
    turn: Option<Vec<u8>>,
    /// Whether the lists of both sides are here, so that only the rest of the exchange may come.
    agreeing: bool,
    /// A message that is done, whose memory the next one gets.
    pub(crate) spare: Vec<u8>,
    /// The signatures that the server takes from a user (RFC 8308 section 3.1).
    pub(crate) signatures: Option<Vec<u8>>,
    /// What the last exchange came to.
    pub(crate) agreed: Option<Agreed>,
    /// How many times keys were agreed on.
    pub(crate) rounds: u32,
}

/// A server that said its name.
pub struct Greeted<S>(Transport<S>);
impl<S: Stream> Greeted<S> {
    /// Begin a session over a stream.
    pub fn open(stream: S, offer: Offer) -> Result<Self> {
        let mut this = Transport::new(stream, offer);
        this.greet()?;
        Ok(Self(this))
    }
    /// The name that the server gave itself.
    pub fn server(&self) -> &[u8] {
        self.0.peer()
    }
    /// Agree on keys.
    pub fn agree(self) -> Result<Unproven<S>> {
        let mut this = self.0;
        this.exchange(None)?;
        if this.informed {
            this.inform(&[(RETOLD, b"0")])?;
        }
        Ok(Unproven(this))
    }
}

/// A server that has a key, and signed the exchange with it. Whether that key is
/// the right one is for the caller to say.
pub struct Unproven<S>(Transport<S>);
impl<S: Stream> Unproven<S> {
    /// Begin a session over a stream, and agree on keys.
    pub fn open(stream: S, offer: Offer) -> Result<Self> {
        Greeted::open(stream, offer)?.agree()
    }
    pub fn stream(&self) -> &S {
        &self.0.stream
    }
    /// The public key of the host, in the form of SSH.
    pub fn key(&self) -> &[u8] {
        &self.0.host
    }

    /// Whether a ticket vouches for the server, and for the key if there is one.
    pub fn vouched(&self) -> bool {
        self.0.context.is_some()
    }

    /// The key is the right one.
    pub fn accept(self) -> super::Login<S> {
        super::Login::new(self.0)
    }
}

impl<S: Stream> Transport<S> {
    pub(crate) fn new(stream: S, offer: Offer) -> Self {
        let mut version = VERSION.to_vec();
        if !offer.addendum.is_empty() {
            version.push(b' ');
            version.extend(&offer.addendum);
        }
        Self {
            stream,
            room: vec![0; ROOM],
            from: 0,
            to: 0,
            out: Vec::new(),
            gone: 0,
            sends: Cipher::plain(),
            gets: Cipher::plain(),
            packs: None,
            unpacks: None,
            packed: [Packed::No; 2],
            inside: false,
            strict: false,
            versions: [version, Vec::new()],
            session: Vec::new(),
            offer,
            host: Vec::new(),
            proof: Vec::new(),
            context: None,
            first: None,
            guest: None,
            bound: false,
            pings: false,
            pongs: Held::default(),
            exchanging: false,
            own: Vec::new(),
            all: Vec::new(),
            groups: None,
            serves: false,
            informed: false,
            retold: false,
            windows: Windows::default(),
            held: Held::default(),
            turn: None,
            agreeing: false,
            spare: Vec::new(),
            signatures: None,
            agreed: None,
            rounds: 0,
        }
    }
    /// Read more, after what waits is out.
    fn more(&mut self) -> Result<()> {
        // What came during that can be all that comes for now.
        match self.drain()? {
            true => Ok(()),
            false => self.fill(S::read),
        }
    }
    /// Read once, as `read` does it.
    pub(crate) fn fill(
        &mut self,
        read: impl FnOnce(&mut S, &mut [u8]) -> std::io::Result<usize>,
    ) -> Result<()> {
        if self.to == self.room.len() {
            self.room.copy_within(self.from..self.to, 0);
            self.to -= self.from;
            self.from = 0;
        }
        // Only `drain` reads on when a whole packet is there.
        if self.to == self.room.len() {
            self.room.resize(self.to + ROOM, 0);
        }
        match read(&mut self.stream, &mut self.room[self.to..])? {
            0 => Err(Error::Cut),
            n => {
                self.to += n;
                Ok(())
            }
        }
    }
    /// Read once what there is. The answer is whether there was something.
    pub(crate) fn glance(&mut self) -> Result<bool> {
        match self.fill(S::read_now) {
            Err(Error::Io(e)) if later(&e) => Ok(false),
            done => done.map(|()| true),
        }
    }
    pub(crate) fn flush(&mut self) -> Result<()> {
        self.drain().map(drop)
    }
    /// What can be here at most of what came and nobody has taken. Up to `ALL` it is more than all
    /// that the other side was allowed to send, so one that keeps to that does not come to the end of
    /// it, however much waits to go out, and this side need not stop reading to save memory.
    ///
    /// The windows are those of the channels that are open here: 8 MB for curl, which has one channel,
    /// and 2 MB for each channel of ssh and sshd. Nobody has a window before the login.
    pub(crate) fn most(&self) -> usize {
        match self.inside {
            true => ALL.min(BESIDE + EACH * (self.windows.sum() + self.held.used)),
            false => ROOM,
        }
    }
    /// Write all that waits. The other side can be doing the same, and then takes nothing until this
    /// one reads. So this reads too, and leaves what came to whoever asks for the next packet. The
    /// answer is whether something came.
    fn drain(&mut self) -> Result<bool> {
        let mut came = false;
        loop {
            let wrote = match self.gone < self.out.len() {
                true => self.stream.write_now(&self.out[self.gone..]).map(Some),
                false => self.stream.rest_now().map(|()| None),
            };
            match wrote {
                Ok(None) => break,
                Ok(Some(0)) => return Err(Error::Cut),
                Ok(Some(n)) => {
                    self.gone += n;
                    continue;
                }
                Err(e) if later(&e) => {}
                Err(e) => return Err(e.into()),
            }
            // A small packet takes several times more as it came than when it is held.
            if self.inside && !self.agreeing && self.to - self.from > ROOM / 2 {
                self.store()?;
            }
            if self.held.len() + self.to - self.from > self.most() {
                return Err(TOO_MUCH);
            }
            match self.glance()? {
                true => came = true,
                false => self.stream.either()?,
            }
        }
        if !self.out.is_empty() {
            self.stream.flush()?;
            self.out.clear();
            self.gone = 0;
        }
        Ok(came)
    }
    /// Exchange the names of both sides (section 4.2).
    pub(crate) fn greet(&mut self) -> Result<()> {
        /// The lines that a server may send ahead of its name, and their size.
        const LINES: usize = 1024;
        const LINE: usize = 8192;
        let own = usize::from(self.serves);
        let name = crate::config::shown(&self.versions[own]);
        log::debug(&format!("Local version string {name}"));
        self.out.extend(&self.versions[own]);
        self.out.extend(b"\r\n");
        self.flush()?;
        for _ in 0..LINES {
            let end = loop {
                let there = &self.room[self.from..self.to];
                match there.iter().position(|b| *b == b'\n') {
                    Some(end) => break end,
                    None if there.len() > LINE => return Err(Error::Foreign),
                    None => self.more()?,
                }
            };
            let line = &self.room[self.from..self.from + end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.starts_with(b"SSH-") {
                let (error, said): (_, &[u8]) = match version(&line[4..]) {
                    Some((2, _) | (1, 99)) => {
                        let text = crate::config::shown(&line[4..]);
                        if let Some((number, software)) = text.split_once('-') {
                            log::debug(&format!(
                                "Remote protocol version {number}, remote software version {software}"
                            ));
                        }
                        self.versions[1 - own] = line.to_vec();
                        self.from += end + 1;
                        return Ok(());
                    }
                    Some((other, _)) => (
                        Error::Version(other),
                        b"Protocol major versions differ.\r\n",
                    ),
                    None => (
                        Error::Name(String::from_utf8_lossy(line).into()),
                        b"Invalid SSH identification string.\r\n",
                    ),
                };
                if self.serves {
                    self.out.extend(said);
                    self.flush()?;
                }
                return Err(error);
            }
            self.from += end + 1;
        }
        Err(Error::Foreign)
    }
    /// The name that the other side gave itself.
    pub(crate) fn peer(&self) -> &[u8] {
        &self.versions[usize::from(!self.serves)]
    }

    /// The next packet that is here as a whole, whatever it is.
    fn opened(&mut self) -> Result<Option<Vec<u8>>> {
        if self.turn.is_some() {
            return Ok(self.turn.take());
        }
        loop {
            let (size, known) = self.gets.expects(&mut self.room[self.from..self.to])?;
            if !known || self.to - self.from < size {
                return Ok(None);
            }
            let packet = &mut self.room[self.from..self.from + size];
            let inside = match self.gets.open(packet) {
                Err(_) if self.gets.waits() => continue,
                inside => inside?,
            };
            let payload = &packet[inside];
            let payload = match &mut self.unpacks {
                Some(unpacker) => {
                    // A small packet can stand for a lot of bytes.
                    let mut work = Work::limited(4 * MOST as u64);
                    unpacker
                        .unpack(payload, &mut work)
                        .map_err(|_| Error::Altered)?
                }
                None => {
                    let mut own = std::mem::take(&mut self.spare);
                    own.clear();
                    own.extend(payload);
                    own
                }
            };
            // It can be a password until the user is logged in.
            if self.serves && !self.inside {
                bu_sys::wipe(&mut self.room[self.from..self.from + size]);
            }
            self.from += size;
            if self.from == self.to {
                (self.from, self.to) = (0, 0);
                self.room.truncate(ROOM);
                self.room.shrink_to_fit();
            }
            if payload.is_empty() {
                return Err(Error::SHORT);
            }
            if log::shows(Level::Debug3) {
                log::at(
                    Level::Debug3,
                    &format!("receive packet: type {}", payload[0]),
                );
            }
            return Ok(Some(payload));
        }
    }
    /// The next packet, whatever it is.
    fn packet(&mut self) -> Result<Vec<u8>> {
        loop {
            if let Some(packet) = self.opened()? {
                return Ok(packet);
            }
            self.more()?;
        }
    }
    /// Open what is here and hold it, up to a packet that is for this layer to act on.
    fn store(&mut self) -> Result<()> {
        while self.turn.is_none() {
            let Some(packet) = self.opened()? else {
                break;
            };
            if matches!(packet[0], DISCONNECT | KEXINIT..=49) {
                self.turn = Some(packet);
            } else if let Some(packet) = self.sift(packet, false)? {
                self.hold(packet)?;
            }
        }
        Ok(())
    }
    fn hold(&mut self, mut packet: Vec<u8>) -> Result<()> {
        self.held.used += self.windows.used(&packet);
        if self.held.with(&packet) > self.most() {
            return Err(TOO_MUCH);
        }
        self.held.push(&packet);
        // It can be a password, as above.
        if !self.inside {
            bu_sys::wipe(&mut packet);
        }
        self.spare = packet;
        Ok(())
    }
    /// The next packet that is not only about the transport (section 11). `bare`
    /// lets nothing through but what belongs to the exchange.
    pub(crate) fn next(&mut self, bare: bool) -> Result<Vec<u8>> {
        loop {
            let packet = self.packet()?;
            if let Some(packet) = self.sift(packet, bare)? {
                return Ok(packet);
            }
        }
    }
    /// Take what is only about the transport out of the packets.
    fn sift(&mut self, packet: Vec<u8>, bare: bool) -> Result<Option<Vec<u8>>> {
        match packet[0] {
            DISCONNECT => {
                let mut fields = Fields(&packet[1..]);
                let code = fields.number().unwrap_or(0);
                let why = String::from_utf8_lossy(fields.string().unwrap_or_default());
                // It is for a terminal, which some letters would do more to.
                let why = why.chars().take(300).map(shown).collect();
                Err(Error::Left(code, why))
            }
            IGNORE | UNIMPLEMENTED | DEBUG | EXT_INFO if bare => {
                Err(Error::Wrong("a message that has no place in the exchange"))
            }
            IGNORE | UNIMPLEMENTED | DEBUG => Ok(None),
            PONG if !bare => Ok(None),
            PING if self.rounds == 0 => Err(Error::Wrong("a ping ahead of the first keys")),
            PING if !bare => self.answer(packet).map(|()| None),
            EXT_INFO => {
                log::debug("SSH2_MSG_EXT_INFO received");
                let mut fields = Fields(&packet[1..]);
                for _ in 0..fields.number()? {
                    let (name, value) = (fields.string()?, fields.string()?);
                    let [own, text] = [name, value].map(crate::config::shown);
                    log::debug(&format!("{own}=<{text}>"));
                    if name == SIGNATURES {
                        self.signatures = Some(value.to_vec());
                    }
                    self.retold |= name == RETOLD;
                    self.bound |= name == OFFER && value == b"0";
                    self.pings |= name == PINGS && value == b"0";
                }
                Ok(None)
            }
            _ => {
                if self.windows.hear(&packet)? {
                    return Ok(Some(packet));
                }
                self.spare = packet;
                Ok(None)
            }
        }
    }
    /// Answer a ping, or keep the answer until the new keys are here.
    fn answer(&mut self, mut ping: Vec<u8>) -> Result<()> {
        Fields(&ping[1..]).string()?;
        ping[0] = PONG;
        self.trim();
        let most = if self.inside { ANSWERS } else { ROOM };
        if self.pongs.with(&ping) > PONGS || self.out.len() - self.gone > most {
            return Err(TOO_MUCH);
        }
        match self.exchanging {
            true => self.pongs.push(&ping),
            false => self.say(&ping)?,
        }
        self.spare = ping;
        Ok(())
    }
    /// What is out makes room when that is not much work.
    pub(crate) fn trim(&mut self) {
        if self.gone >= self.out.len() - self.gone {
            self.out.drain(..self.gone);
            self.gone = 0;
        }
    }
    /// Tell the other side about extensions.
    pub(crate) fn inform(&mut self, all: &[(&[u8], &[u8])]) -> Result<()> {
        let mut message = vec![EXT_INFO];
        message.number(all.len() as u32);
        for (name, value) in all {
            message.string(name);
            message.string(value);
        }
        self.say(&message)
    }
    /// The next message for the layers above, of those that have come.
    pub(crate) fn come(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            if self.held.len() > 0 {
                let mut message = std::mem::take(&mut self.spare);
                self.held.pop(&mut message, !self.inside);
                return Ok(Some(message));
            }
            let Some(packet) = self.opened()? else {
                return Ok(None);
            };
            if let Some(packet) = self.sift(packet, false)? {
                if let Some(message) = self.above(packet)? {
                    return Ok(Some(message));
                }
            }
        }
    }
    /// Agree on new keys if a packet asks for them, and keep it otherwise.
    fn above(&mut self, packet: Vec<u8>) -> Result<Option<Vec<u8>>> {
        match packet[0] {
            KEXINIT => self.exchange(Some(packet)).map(|()| None),
            NEWKEYS | KEX_INIT..=49 => {
                Err(Error::Wrong("a part of an exchange that did not begin"))
            }
            _ => Ok(Some(packet)),
        }
    }
    /// The next message for the layers above.
    pub(crate) fn recv(&mut self) -> Result<Vec<u8>> {
        loop {
            if let Some(message) = self.come()? {
                return Ok(message);
            }
            self.more()?;
        }
    }
    /// Send a message, or keep it for `flush`. New keys come first when they are
    /// due.
    pub(crate) fn send(&mut self, message: &[u8]) -> Result<()> {
        if self.due() {
            self.exchange(None)?;
        }
        self.say(message)?;
        if self.out.len() > FULL {
            self.flush()?;
        }
        Ok(())
    }
    /// Whether the keys have done enough.
    pub(crate) fn due(&self) -> bool {
        let ways = [&self.sends, &self.gets];
        ways.iter()
            .any(|way| way.spent > self.offer.limit || way.packets() >= PACKETS_LAST)
    }
    pub(crate) fn say(&mut self, message: &[u8]) -> Result<()> {
        if log::shows(Level::Debug3) {
            log::at(Level::Debug3, &format!("send packet: type {}", message[0]));
        }
        self.windows.say(message);
        match &mut self.packs {
            Some(packer) => self.sends.seal(&packer.pack(message)?, &mut self.out),
            None => self.sends.seal(message, &mut self.out),
        }
    }
    /// The number of the last packet that came.
    pub(crate) fn last(&self) -> u32 {
        self.gets.number().wrapping_sub(1)
    }
    /// Tell the other side that a message means nothing here (section 11.4).
    pub(crate) fn unknown(&mut self) -> Result<()> {
        let mut message = vec![UNIMPLEMENTED];
        message.number(self.last());
        self.send(&message)
    }
    /// The user is logged in, which is when one kind of compression begins.
    /// The other kind goes on as it is: only new keys start its streams again.
    pub(crate) fn enter(&mut self) {
        self.inside = true;
        if self.packed[0] == Packed::Late {
            self.packs = Some(Packer::new());
        }
        if self.packed[1] == Packed::Late {
            self.unpacks = Some(Unpacker::new());
        }
    }
    /// Start the compression that is on again, as new keys do.
    fn pack(&mut self) {
        let on = |way| way == Packed::Now || way == Packed::Late && self.inside;
        self.packs = on(self.packed[0]).then(Packer::new);
        self.unpacks = on(self.packed[1]).then(Unpacker::new);
    }

    /// Our lists for an exchange, of which `offered` is the first.
    fn lists(&self, offered: &[&'static str]) -> Result<Vec<u8>> {
        let first = self.session.is_empty();
        let mut message = vec![KEXINIT];
        message.extend(bu_cipher::random::<16>()?);
        let mut exchanges = offered.to_vec();
        if first {
            exchanges.extend(STRICT[usize::from(self.serves)]);
        }
        if first {
            exchanges.push(INFORMED[usize::from(self.serves)]);
        }
        let hosts = self.hosts(offered.iter().any(|name| ticket::plain(name).is_some()));
        let packed = self.packings();
        let (ciphers, macs) = (&self.offer.ciphers[..], &self.offer.macs[..]);
        let lists = [
            &exchanges[..],
            &hosts,
            ciphers,
            ciphers,
            macs,
            macs,
            packed,
            packed,
            &[],
            &[],
        ];
        for list in lists {
            message.string(list.join(",").as_bytes());
        }
        // No guess follows, and the number is for later versions.
        message.push(0);
        message.number(0);
        Ok(message)
    }
    fn packings(&self) -> &'static [&'static str] {
        match self.offer.packed {
            true => self.offer.packings,
            false => &["none"],
        }
    }
    /// The kinds of host keys. An exchange with a ticket needs none (RFC 4462 section 5), which a
    /// server says only if it has none.
    fn hosts(&self, ticket: bool) -> Vec<&'static str> {
        let none = ticket.then_some(NO_KEY);
        if self.serves {
            let own = self.own.iter().flat_map(|own| own.names.clone());
            let own: Vec<_> = own.collect();
            return if own.is_empty() {
                none.into_iter().collect()
            } else {
                own
            };
        }
        let hosts = self.offer.hosts.iter();
        let mut all: Vec<_> = match self.offer.signatures.is_empty() {
            true => hosts
                .flat_map(|kind| kind.algorithms().split(','))
                .collect(),
            false => self.offer.signatures.clone(),
        };
        all.extend(none);
        all
    }

    /// Agree on new keys (section 7). `theirs` is how the other side began, if it
    /// did.
    pub(crate) fn exchange(&mut self, theirs: Option<Vec<u8>>) -> Result<()> {
        let begun = self.offer.begin.as_mut().and_then(|begin| begin());
        let mut offered = match begun.is_some() || self.offer.judge.is_some() {
            true => self.offer.ticketed.clone(),
            false => Vec::new(),
        };
        offered.extend(&self.offer.exchanges);
        let ours = self.lists(&offered)?;
        self.agreeing = theirs.is_some();
        self.exchanging = true;
        self.say(&ours)?;
        log::debug("SSH2_MSG_KEXINIT sent");
        // The other side finds out from them when there is nothing in common, even if its own
        // lists are here already and this side gives up without reading more.
        self.flush()?;
        let theirs = match theirs {
            Some(theirs) => theirs,
            None => self.begun()?,
        };
        self.agreeing = true;
        log::debug("SSH2_MSG_KEXINIT received");
        let sides = ["client", "server"];
        let own = usize::from(self.serves);
        proposal(&format!("local {}", sides[own]), &ours);
        proposal(&format!("peer {}", sides[1 - own]), &theirs);
        let agreed = self.settle(&theirs, &offered)?;
        agreed.tell(self.serves);
        let ticket = ticket::plain(agreed.exchange).is_some();
        let made = match (self.serves, ticket, begun) {
            (true, true, _) => ticket::answer(self, &agreed, [&theirs, &ours])?,
            (true, false, _) => crate::serve::answer(self, &agreed, [&theirs, &ours])?,
            (false, true, Some(begun)) => ticket::ask(self, &agreed, [&ours, &theirs], begun)?,
            _ => self.ask(&agreed, [&ours, &theirs])?,
        };
        self.renew(&agreed, &made)
    }
    /// How the other side begins an exchange that we began.
    fn begun(&mut self) -> Result<Vec<u8>> {
        loop {
            let packet = self.next(false)?;
            match packet[0] {
                KEXINIT => return Ok(packet),
                _ if self.session.is_empty() => {
                    return Err(Error::Wrong("something ahead of the exchange"));
                }
                // It was on its way when we began.
                _ => {
                    let held = self.hold(packet);
                    held.map_err(|_| Error::Wrong("too much instead of its new keys"))?;
                }
            }
        }
    }
    /// What both sides have in common. The order of the client counts.
    fn settle(&mut self, theirs: &[u8], offered: &[&'static str]) -> Result<Agreed> {
        let their = Lists::read(theirs)?;
        let first = self.session.is_empty();
        if first {
            let other = &STRICT[usize::from(!self.serves)];
            let has = |name: &str| names(their.lists[0]).any(|one| one == name.as_bytes());
            self.strict = other.iter().any(|name| has(name));
            self.informed = has(INFORMED[usize::from(!self.serves)]);
            // Nothing may come ahead of the lists then.
            if self.strict && self.gets.number() != 1 {
                return Err(Error::Wrong("something ahead of the exchange"));
            }
        }
        let pick = |own: &[&'static str], at: usize, what| {
            let same = |name: &[u8]| own.iter().copied().find(|own| own.as_bytes() == name);
            let there = |own: &&str| names(their.lists[at]).any(|name| name == own.as_bytes());
            let found = match self.serves {
                false => own.iter().copied().find(there),
                true => names(their.lists[at]).find_map(same),
            };
            let theirs = || {
                String::from_utf8_lossy(their.lists[at])
                    .chars()
                    .map(shown)
                    .collect()
            };
            found.ok_or_else(|| Error::Apart(what, theirs()))
        };
        let offer = &self.offer;
        let exchange = pick(offered, 0, "key exchanges")?;
        let plain = ticket::plain(exchange);
        let hosts = self.hosts(plain.is_some());
        // Each list comes for what the client sends, and then for what it gets.
        let (to, from) = if self.serves { (1, 0) } else { (0, 1) };
        let ciphers = [
            pick(&offer.ciphers, 2 + to, "ciphers")?,
            pick(&offer.ciphers, 2 + from, "ciphers")?,
        ];
        let mut macs = [""; 2];
        for (at, side) in [to, from].into_iter().enumerate() {
            if !Cipher::whole(ciphers[at]) {
                macs[at] = pick(&offer.macs, 4 + side, "MACs")?;
            }
        }
        let own = self.packings();
        let packed = [
            Packed::named(pick(own, 6 + to, "ways to compress")?),
            Packed::named(pick(own, 6 + from, "ways to compress")?),
        ];
        let agreed = Agreed {
            exchange,
            plain: plain.unwrap_or(exchange),
            host: pick(&hosts, 1, "kinds of host keys")?,
            ciphers,
            macs,
            packed,
            bare: first && self.strict,
        };
        let guessed = |at: usize, own: &str| names(their.lists[at]).next() == Some(own.as_bytes());
        let right = guessed(0, offered[0]) && guessed(1, hosts[0]);
        if their.guess && !right {
            self.next(agreed.bare)?;
        }
        Ok(agreed)
    }
    /// The side of the client: send one half, get the other, and check that the
    /// server signed all of it. `begun` has both beginnings.
    fn ask(&mut self, agreed: &Agreed, begun: [&[u8]; 2]) -> Result<Made> {
        let (secret, group, first) = if kex::theirs(agreed.exchange) {
            let (secret, group) = self.group(agreed, [GROUP_REQUEST, GROUP])?;
            (secret, group, GROUP_INIT)
        } else {
            (Secret::new(agreed.exchange)?, Vec::new(), KEX_INIT)
        };
        let half = secret.public();
        let mut message = vec![first];
        message.string(&half);
        self.say(&message)?;
        let reply = self.next(agreed.bare)?;
        // Each answer has the next number.
        if reply[0] != first + 1 {
            return Err(Error::Wrong("something else than its half of the exchange"));
        }
        let mut fields = Fields(&reply[1..]);
        let (key, theirs, signature) = (fields.string()?, fields.string()?, fields.string()?);
        let shared = secret.shared(theirs)?;
        let hash = self.told(agreed, begun, key, &group, [&half, theirs], &shared);
        // A certificate comes in place of the key when both sides agreed on one.
        let algorithm = agreed.host.as_bytes();
        let certificate = match plain(algorithm) == algorithm {
            true => None,
            false => Some(Certificate::read(key)?),
        };
        let own = certificate.as_ref().map_or(key, |own| &own.key);
        host::check(own, plain(algorithm), &hash, signature)?;
        if self.session.is_empty() {
            self.host = key.to_vec();
            self.proof = signature.to_vec();
        } else if !self.host.is_empty() && self.host != key {
            return Err(Error::Wrong(
                "another host key in the middle of the session",
            ));
        }
        Ok(Made { shared, hash })
    }
    /// Get a group from the server (RFC 4419 section 3). The second result is what both sides
    /// said about it.
    pub(crate) fn group(
        &mut self,
        agreed: &Agreed,
        [asks, answers]: [u8; 2],
    ) -> Result<(Secret, Vec<u8>)> {
        let mut said = Vec::new();
        SIZES.into_iter().for_each(|size| said.number(size));
        self.say(&[&[asks], &said[..]].concat())?;
        let reply = self.next(agreed.bare)?;
        if reply[0] != answers {
            return Err(Error::Wrong("something else than a group"));
        }
        let mut fields = Fields(&reply[1..]);
        let (modulus, base) = (fields.integer()?, fields.integer()?);
        said.integer(modulus);
        said.integer(base);
        Ok((Secret::within(modulus, base)?, said))
    }
    /// The hash of an exchange: what each side said, the host key, the group if someone chose it,
    /// both halves, and the secret.
    pub(crate) fn told(
        &self,
        agreed: &Agreed,
        begun: [&[u8]; 2],
        key: &[u8],
        group: &[u8],
        halves: [&[u8]; 2],
        shared: &[u8],
    ) -> Vec<u8> {
        let mut told = Vec::new();
        let versions = self.versions.iter().map(|version| &version[..]);
        for part in versions.chain(begun).chain([key]) {
            told.string(part);
        }
        told.extend(group);
        halves.into_iter().for_each(|half| told.string(half));
        told.extend(shared);
        bu_cipher::hash(kex::bits(agreed.plain), &told)
    }
    /// Take the new keys into use (section 7.3).
    fn renew(&mut self, agreed: &Agreed, made: &Made) -> Result<()> {
        if self.session.is_empty() {
            self.session = made.hash.clone();
        }
        let session = self.session.clone();
        let common = Common {
            bits: kex::bits(agreed.plain),
            shared: &made.shared,
            hash: &made.hash,
            session: &session,
        };
        let strict = self.strict;
        let keys = |at: usize, side: usize, now: u32| {
            let make = |what: u8, size| common.key(b'A' + 2 * what + side as u8, size);
            let seq = if strict { 0 } else { now };
            Cipher::new(agreed.ciphers[at], agreed.macs[at], seq, make)
        };
        let (to, from) = if self.serves { (1, 0) } else { (0, 1) };
        self.say(&[NEWKEYS])?;
        log::debug("SSH2_MSG_NEWKEYS sent");
        self.sends = keys(0, to, self.sends.number());
        if self.next(agreed.bare)? != [NEWKEYS] {
            return Err(Error::Wrong("something else than the new keys"));
        }
        log::debug("SSH2_MSG_NEWKEYS received");
        self.gets = keys(1, from, self.gets.number());
        self.packed = agreed.packed;
        self.agreed = Some(agreed.clone());
        self.pack();
        self.rounds += 1;
        self.agreeing = false;
        self.exchanging = false;
        while self.pongs.len() > 0 {
            let mut answer = std::mem::take(&mut self.spare);
            self.pongs.pop(&mut answer, false);
            self.say(&answer)?;
            self.spare = answer;
        }
        Ok(())
    }
}
/// Tell what one side has for an exchange.
fn proposal(who: &str, message: &[u8]) {
    const NAMES: [&str; 10] = [
        "KEX algorithms",
        "host key algorithms",
        "ciphers ctos",
        "ciphers stoc",
        "MACs ctos",
        "MACs stoc",
        "compression ctos",
        "compression stoc",
        "languages ctos",
        "languages stoc",
    ];
    if !log::shows(Level::Debug2) {
        return;
    }
    let say = |line: &str| log::at(Level::Debug2, line);
    say(&format!("{who} KEXINIT proposal"));
    if let Ok(all) = Lists::read(message) {
        for (name, list) in NAMES.iter().zip(all.lists) {
            say(&format!("{name}: {}", crate::config::shown(list)));
        }
        say(&format!("first_kex_follows {}", u8::from(all.guess)));
    }
}
/// A key of this host, and what it is called.
#[derive(Clone)]
pub(crate) struct Own {
    pub(crate) key: Signer,
    /// What the client sees of it: the public key, or a certificate about it.
    pub(crate) shown: Vec<u8>,
    /// The names for it that the lists have, the best one first.
    pub(crate) names: Vec<&'static str>,
}
#[cfg(any(test, feature = "fixture"))]
impl Own {
    pub(crate) fn new(key: std::sync::Arc<crate::Key>) -> Self {
        Self {
            shown: key.public().to_vec(),
            names: key.kind().algorithms().split(',').collect(),
            key: Signer::Own(key),
        }
    }
}
/// A letter from the other side as it may go to a terminal, which some would do more to.
fn shown(c: char) -> char {
    match c.is_control() {
        true => '?',
        false => c,
    }
}
/// What both sides chose for an exchange. The first of two is for what goes out.
#[derive(Clone)]
pub struct Agreed {
    pub exchange: &'static str,
    /// The same without its ticket, if it has one.
    pub(crate) plain: &'static str,
    /// The signature of the host key.
    pub host: &'static str,
    pub ciphers: [&'static str; 2],
    /// The MACs, or nothing for a cipher that has its own.
    pub macs: [&'static str; 2],
    packed: [Packed; 2],
    /// Whether nothing else may come before the keys.
    pub(crate) bare: bool,
}
impl Agreed {
    fn tell(&self, serves: bool) {
        log::debug(&format!("kex: algorithm: {}", self.exchange));
        log::debug(&format!("kex: host key algorithm: {}", self.host));
        let ways = ["server->client", "client->server"];
        for (way, at) in [
            (ways[usize::from(serves)], 1),
            (ways[usize::from(!serves)], 0),
        ] {
            // One of these has no MAC of its own.
            let mac = Some(self.macs[at]).filter(|name| !name.is_empty());
            log::debug(&format!(
                "kex: {way} cipher: {} MAC: {} compression: {}",
                self.ciphers[at],
                mac.unwrap_or("<implicit>"),
                self.packings()[at],
            ));
        }
    }
    /// How what goes out is compressed, and what comes in.
    fn packings(&self) -> [&'static str; 2] {
        self.packed.map(|way| match way {
            Packed::No => "none",
            Packed::Late => "zlib@openssh.com",
            Packed::Now => "zlib",
        })
    }
}
/// The secret, in the form that goes into the hashes, and the hash of all of it.
pub(crate) struct Made {
    pub(crate) shared: Vec<u8>,
    pub(crate) hash: Vec<u8>,
}

/// The version in a name of either side, after its `SSH-`: two numbers with a period between them.
fn version(name: &[u8]) -> Option<(u32, u32)> {
    let end = name.iter().position(|b| *b == b'-')?;
    let (major, minor) = str::from_utf8(&name[..end]).ok()?.split_once('.')?;
    let number = |text: &str| {
        let digits = text.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| text.parse().ok())?
    };
    Some((number(major)?, number(minor)?))
}
