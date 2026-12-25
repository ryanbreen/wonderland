//! Packets and keys (RFC 4253): both sides agree on keys at the start and again
//! after a gigabyte (section 9), and with strict key exchange
//! (draft-ietf-sshm-strict-kex) no packet can be added or lost before the first
//! keys.
use super::{
    cipher::{self, Cipher, MACS, MOST},
    host::{self, Kind},
    kex::{self, Common, Lists, Secret, EXCHANGES, SIZES, THEIRS},
    wire::{names, Fields, Put},
    Error, Result,
};
use bu_flate::{Packer, Unpacker, Work};
use std::{
    collections::VecDeque,
    io::{Read, Write},
};

pub(crate) mod number {
    //! The numbers of the messages here.
    pub(crate) const DISCONNECT: u8 = 1;
    pub(crate) const IGNORE: u8 = 2;
    pub(crate) const UNIMPLEMENTED: u8 = 3;
    pub(crate) const DEBUG: u8 = 4;
    pub(crate) const SERVICE_REQUEST: u8 = 5;
    pub(crate) const SERVICE_ACCEPT: u8 = 6;
    pub(crate) const EXT_INFO: u8 = 7;
    pub(crate) const KEXINIT: u8 = 20;
    pub(crate) const NEWKEYS: u8 = 21;
    pub(crate) const KEX_INIT: u8 = 30;
    /// Those of RFC 4419, for a group that the server chooses.
    pub(crate) const GROUP: u8 = 31;
    pub(crate) const GROUP_INIT: u8 = 32;

    pub(crate) const GROUP_REQUEST: u8 = 34;
}
use number::*;

const VERSION: &[u8] = b"SSH-2.0-Wonderland";
/// The signs of strict key exchange, from a client and from a server. The names
/// with an address are what servers had before the draft.
const STRICT: [[&str; 2]; 2] = [
    ["kex-strict-c", "kex-strict-c-v00@openssh.com"],
    ["kex-strict-s", "kex-strict-s-v00@openssh.com"],
];
/// When new keys are due (RFC 4253 section 9).
const KEYS_LAST: u64 = 1 << 30;
/// What waits at most before it goes out.
const FULL: usize = 256 * 1024;
/// What the other side can send at most between our lists for new keys and its own.
/// The windows allow half of it, and each message counts for what it takes here.
const HELD: usize = 16 << 20;

/// What a client asks for.
pub struct Offer {
    /// The kinds of host keys, the best one first.
    pub hosts: Vec<Kind>,
    /// Whether to ask for compression, which a server need not have.
    pub packed: bool,
    /// The ways to compress, if so.
    pub(crate) packings: &'static [&'static str],
    pub(crate) exchanges: Vec<&'static str>,
    pub(crate) ciphers: Vec<&'static str>,
    pub(crate) macs: Vec<&'static str>,
    /// The bytes after which new keys are due.
    pub(crate) limit: u64,
}
impl Default for Offer {
    fn default() -> Self {
        Self {
            hosts: Kind::ALL.to_vec(),
            packed: false,
            packings: &["zlib@openssh.com", "zlib", "none"],
            exchanges: EXCHANGES.to_vec(),
            ciphers: cipher::ciphers(),
            macs: MACS.to_vec(),
            limit: KEYS_LAST,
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
    out: Vec<u8>,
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
    offer: Offer,
    pub(crate) host: Vec<u8>,
    /// The keys of the host on the side of a server, which only tests have.
    #[cfg(any(test, feature = "fixture"))]
    pub(crate) own: Vec<std::sync::Arc<crate::Key>>,
    /// Whether this is that side.
    pub(crate) serves: bool,
    /// What came while this side was waiting for new keys.
    held: VecDeque<Vec<u8>>,
    /// The signatures that the server takes from a user (RFC 8308 section 3.1).
    pub(crate) signatures: Option<Vec<u8>>,
    /// How many times keys were agreed on.
    pub(crate) rounds: u32,
}

/// A server that has a key, and signed the exchange with it. Whether that key is
/// the right one is for the caller to say.
pub struct Unproven<S>(Transport<S>);
impl<S: Read + Write> Unproven<S> {
    /// Begin a session over a stream, and agree on keys.
    pub fn open(stream: S, offer: Offer) -> Result<Self> {
        let mut this = Transport::new(stream, offer);
        this.greet()?;
        this.exchange(None)?;
        Ok(Self(this))
    }
    /// The public key of the host, in the form of SSH.
    pub fn key(&self) -> &[u8] {
        &self.0.host
    }
    /// The key is the right one.
    pub fn accept(self) -> super::Login<S> {
        super::Login::new(self.0)
    }
}

impl<S: Read + Write> Transport<S> {
    pub(crate) fn new(stream: S, offer: Offer) -> Self {
        Self {
            stream,
            room: vec![0; MOST + (64 << 10)],
            from: 0,
            to: 0,
            out: Vec::new(),
            sends: Cipher::plain(),
            gets: Cipher::plain(),
            packs: None,
            unpacks: None,
            packed: [Packed::No; 2],
            inside: false,
            strict: false,
            versions: [VERSION.to_vec(), Vec::new()],
            session: Vec::new(),
            offer,
            host: Vec::new(),
            #[cfg(any(test, feature = "fixture"))]
            own: Vec::new(),
            serves: false,
            held: VecDeque::new(),
            signatures: None,
            rounds: 0,
        }
    }
    /// Read more, after what waits is out.
    fn more(&mut self) -> Result<()> {
        self.flush()?;
        if self.to == self.room.len() {
            self.room.copy_within(self.from..self.to, 0);
            self.to -= self.from;
            self.from = 0;
        }
        match self.stream.read(&mut self.room[self.to..])? {
            0 => Err(Error::Cut),
            n => {
                self.to += n;
                Ok(())
            }
        }
    }
    pub(crate) fn flush(&mut self) -> Result<()> {
        if !self.out.is_empty() {
            self.stream.write_all(&self.out)?;
            self.stream.flush()?;
            self.out.clear();
        }
        Ok(())
    }
    /// Exchange the names of both sides (section 4.2).
    pub(crate) fn greet(&mut self) -> Result<()> {
        /// The lines that a server may send ahead of its name, and their size.
        const LINES: usize = 1024;
        const LINE: usize = 8192;
        let own = usize::from(self.serves);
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
                if !line.starts_with(b"SSH-2.0-") && !line.starts_with(b"SSH-1.99-") {
                    return Err(Error::Foreign);
                }
                self.versions[1 - own] = line.to_vec();
                self.from += end + 1;
                return Ok(());
            }
            self.from += end + 1;
        }
        Err(Error::Foreign)
    }
    /// The name that the other side gave itself.
    pub(crate) fn peer(&self) -> &[u8] {
        &self.versions[usize::from(!self.serves)]
    }

    /// The next packet, whatever it is.
    fn packet(&mut self) -> Result<Vec<u8>> {
        loop {
            let (size, known) = self.gets.expects(&mut self.room[self.from..self.to])?;
            if known && self.to - self.from >= size {
                let packet = &mut self.room[self.from..self.from + size];
                let inside = self.gets.open(packet)?;
                let payload = &packet[inside];
                let payload = match &mut self.unpacks {
                    Some(unpacker) => {
                        // A small packet can stand for a lot of bytes.
                        let mut work = Work::limited(4 * MOST as u64);
                        unpacker
                            .unpack(payload, &mut work)
                            .map_err(|_| Error::Altered)?
                    }
                    None => payload.to_vec(),
                };
                self.from += size;
                if self.from == self.to {
                    (self.from, self.to) = (0, 0);
                }
                if payload.is_empty() {
                    return Err(Error::SHORT);
                }
                return Ok(payload);
            }
            self.more()?;
        }
    }
    /// The next packet that is not only about the transport (section 11). `bare`
    /// lets nothing through but what belongs to the exchange.
    pub(crate) fn next(&mut self, bare: bool) -> Result<Vec<u8>> {
        loop {
            let packet = self.packet()?;
            match packet[0] {
                DISCONNECT => {
                    let mut fields = Fields(&packet[5.min(packet.len())..]);
                    let why = String::from_utf8_lossy(fields.string().unwrap_or_default());
                    // It is for a terminal, which some letters would do more to.
                    let shown = |c: char| if c.is_control() { '?' } else { c };
                    return Err(Error::Left(why.chars().take(300).map(shown).collect()));
                }
                IGNORE | UNIMPLEMENTED | DEBUG | EXT_INFO if bare => {
                    return Err(Error::Wrong("a message that has no place in the exchange"));
                }
                IGNORE | UNIMPLEMENTED | DEBUG => {}
                EXT_INFO => {
                    let mut fields = Fields(&packet[1..]);
                    for _ in 0..fields.number()? {
                        let (name, value) = (fields.string()?, fields.string()?);
                        if name == b"server-sig-algs" {
                            self.signatures = Some(value.to_vec());
                        }
                    }
                }
                _ => return Ok(packet),
            }
        }
    }
    /// The next message for the layers above.
    pub(crate) fn recv(&mut self) -> Result<Vec<u8>> {
        loop {
            if let Some(held) = self.held.pop_front() {
                return Ok(held);
            }
            let packet = self.next(false)?;
            match packet[0] {
                KEXINIT => self.exchange(Some(packet))?,
                NEWKEYS | KEX_INIT..=49 => {
                    return Err(Error::Wrong("a part of an exchange that did not begin"));
                }
                _ => return Ok(packet),
            }
        }
    }
    /// Send a message, or keep it for `flush`. New keys come first when they are
    /// due.
    pub(crate) fn send(&mut self, message: &[u8]) -> Result<()> {
        if self.sends.spent.max(self.gets.spent) > self.offer.limit {
            self.exchange(None)?;
        }
        self.say(message)?;
        if self.out.len() > FULL {
            self.flush()?;
        }
        Ok(())
    }
    pub(crate) fn say(&mut self, message: &[u8]) -> Result<()> {
        match &mut self.packs {
            Some(packer) => self.sends.seal(&packer.pack(message)?, &mut self.out),
            None => self.sends.seal(message, &mut self.out),
        }
    }
    /// Tell the other side that a message means nothing here (section 11.4).
    pub(crate) fn unknown(&mut self) -> Result<()> {
        let mut message = vec![UNIMPLEMENTED];
        message.number(self.gets.number().wrapping_sub(1));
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

    /// Our lists for an exchange.
    fn lists(&self) -> Result<Vec<u8>> {
        let first = self.session.is_empty();
        let mut message = vec![KEXINIT];
        message.extend(bu_cipher::random::<16>()?);
        let mut exchanges = self.offer.exchanges.clone();
        if first {
            exchanges.extend(STRICT[usize::from(self.serves)]);
        }
        if first && !self.serves {
            exchanges.push("ext-info-c");
        }
        let hosts = self.hosts();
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
    fn hosts(&self) -> Vec<&'static str> {
        let hosts = self.offer.hosts.iter();
        hosts
            .flat_map(|kind| kind.algorithms().split(','))
            .collect()
    }

    /// Agree on new keys (section 7). `theirs` is how the other side began, if it
    /// did.
    pub(crate) fn exchange(&mut self, theirs: Option<Vec<u8>>) -> Result<()> {
        let ours = self.lists()?;
        self.say(&ours)?;
        let theirs = match theirs {
            Some(theirs) => theirs,
            None => self.begun()?,
        };
        let agreed = self.settle(&theirs)?;
        #[cfg(any(test, feature = "fixture"))]
        if self.serves {
            let own = self.own.clone();
            let made = crate::fixture::answer(self, &own, &agreed, [&theirs, &ours])?;
            return self.renew(&agreed, &made);
        }
        let made = self.ask(&agreed, [&ours, &theirs])?;
        self.renew(&agreed, &made)
    }
    /// How the other side begins an exchange that we began.
    fn begun(&mut self) -> Result<Vec<u8>> {
        let mut size = 0;
        loop {
            let packet = self.next(false)?;
            match packet[0] {
                KEXINIT => return Ok(packet),
                _ if self.session.is_empty() => {
                    return Err(Error::Wrong("something ahead of the exchange"));
                }
                // It was on its way when we began.
                _ => {
                    size += packet.len() + 64;
                    if size > HELD {
                        return Err(Error::Wrong("too much instead of its new keys"));
                    }
                    self.held.push_back(packet);
                }
            }
        }
    }
    /// What both sides have in common. The order of the client counts.
    fn settle(&mut self, theirs: &[u8]) -> Result<Agreed> {
        let their = Lists::read(theirs)?;
        let first = self.session.is_empty();
        if first {
            let other = &STRICT[usize::from(!self.serves)];
            let has = |name: &str| names(their.lists[0]).any(|one| one == name.as_bytes());
            self.strict = other.iter().any(|name| has(name));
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
            found.ok_or(Error::Apart(what))
        };
        let offer = &self.offer;
        let hosts = self.hosts();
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
            exchange: pick(&offer.exchanges, 0, "key exchanges")?,
            host: pick(&hosts, 1, "kinds of host keys")?,
            ciphers,
            macs,
            packed,
            bare: first && self.strict,
        };
        let guessed = |at: usize, own: &str| names(their.lists[at]).next() == Some(own.as_bytes());
        let right = guessed(0, offer.exchanges[0]) && guessed(1, hosts[0]);
        if their.guess && !right {
            self.next(agreed.bare)?;
        }
        Ok(agreed)
    }
    /// The side of the client: send one half, get the other, and check that the
    /// server signed all of it. `begun` has both beginnings.
    fn ask(&mut self, agreed: &Agreed, begun: [&[u8]; 2]) -> Result<Made> {
        let (secret, group, first) = match agreed.exchange {
            THEIRS => {
                let (secret, group) = self.group(agreed)?;
                (secret, group, GROUP_INIT)
            }
            name => (Secret::new(name)?, Vec::new(), KEX_INIT),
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
        host::check(key, agreed.host.as_bytes(), &hash, signature)?;
        if self.session.is_empty() {
            self.host = key.to_vec();
        } else if self.host != key {
            return Err(Error::Wrong(
                "another host key in the middle of the session",
            ));
        }
        Ok(Made { shared, hash })
    }
    /// Get a group from the server (RFC 4419 section 3). The second result is what both sides
    /// said about it.
    fn group(&mut self, agreed: &Agreed) -> Result<(Secret, Vec<u8>)> {
        let mut said = Vec::new();
        SIZES.into_iter().for_each(|size| said.number(size));
        self.say(&[&[GROUP_REQUEST], &said[..]].concat())?;
        let reply = self.next(agreed.bare)?;
        if reply[0] != GROUP {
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
        bu_cipher::hash(kex::bits(agreed.exchange), &told)
    }
    /// Take the new keys into use (section 7.3).
    fn renew(&mut self, agreed: &Agreed, made: &Made) -> Result<()> {
        if self.session.is_empty() {
            self.session = made.hash.clone();
        }
        let session = self.session.clone();
        let common = Common {
            bits: kex::bits(agreed.exchange),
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
        self.sends = keys(0, to, self.sends.number());
        if self.next(agreed.bare)? != [NEWKEYS] {
            return Err(Error::Wrong("something else than the new keys"));
        }
        self.gets = keys(1, from, self.gets.number());
        self.packed = agreed.packed;
        self.pack();
        self.rounds += 1;
        Ok(())
    }
}
/// What both sides chose for an exchange. The first of two is for what goes out.
pub(crate) struct Agreed {
    pub(crate) exchange: &'static str,
    pub(crate) host: &'static str,
    ciphers: [&'static str; 2],
    macs: [&'static str; 2],
    packed: [Packed; 2],
    /// Whether nothing else may come before the keys.
    pub(crate) bare: bool,
}
/// The secret, in the form that goes into the hashes, and the hash of all of it.
pub(crate) struct Made {
    pub(crate) shared: Vec<u8>,
    pub(crate) hash: Vec<u8>,
}
