//! What QUIC takes from TLS (RFC 9001): the handshake without its records,
//! and the protection of packets.
use super::cert::Judge;
use super::client::{allows, kept, proven, request, respond};
use super::hello::*;
use super::*;
use std::sync::Arc;

/// The number space of a packet, whose keys come from one step of the
/// handshake. This client sends no early data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Initial,
    Handshake,
    Application,
}

/// What the handshake wants done, in this order.
pub enum Event {
    /// Send this part of the handshake.
    Send(Level, Vec<u8>),
    /// Protect packets with the first of these keys, and open them with the
    /// second one.
    Keys(Level, Box<(Keys, Keys)>),
    /// The transport parameters of the other side (section 8.2), which are
    /// authentic only when the handshake is done.
    Parameters(Vec<u8>),
    Done,
}

/// One side of a handshake.
pub trait Side {
    /// Take the next bytes that arrived at a level, in their order.
    fn read(&mut self, level: Level, data: &[u8]) -> io::Result<Vec<Event>>;
}

/// The error code of a handshake that failed: 0x100 and the alert that TLS
/// would send (section 4.8).
pub fn code(error: &io::Error) -> u64 {
    0x100
        + match Fault::of(error) {
            Some(Fault::Untrusted(_)) => 42,
            Some(Fault::Alert(_)) => 80,
            None => 47,
        }
}

/// The keys of one direction (section 5.1).
pub struct Keys {
    suite: Suite,
    secret: Vec<u8>,
    iv: [u8; 12],
    cipher: Cipher,
    /// The key for the headers, which stays the same when the others change.
    header: Arc<Cipher>,
}
impl Keys {
    fn new(suite: Suite, secret: Vec<u8>) -> Self {
        let bits = suite.bits;
        let header = label(bits, &secret, b"quic hp", &[], suite.kind.key());
        let header = Cipher::new(suite.kind, &header);
        Self::with(suite, secret, Arc::new(header))
    }
    fn with(suite: Suite, secret: Vec<u8>, header: Arc<Cipher>) -> Self {
        let bits = suite.bits;
        let key = label(bits, &secret, b"quic key", &[], suite.kind.key());
        let iv = label(bits, &secret, b"quic iv", &[], 12);
        Self {
            suite,
            iv: iv.try_into().unwrap(),
            cipher: Cipher::new(suite.kind, &key),
            header,
            secret,
        }
    }
    /// The keys of the client and of the server for Initial packets, which
    /// anyone can find who sees the first of them (section 5.2).
    pub fn initial(id: &[u8]) -> (Self, Self) {
        const SALT: [u8; 20] = [
            0x38, 0x76, 0x2c, 0xf7, 0xf5, 0x59, 0x34, 0xb3, 0x4d, 0x17, 0x9a, 0xe6, 0xa4, 0xc8,
            0x0c, 0xad, 0xcc, 0xbb, 0x7f, 0x0a,
        ];
        let secret = hmac(256, &SALT, id);
        let side = |name| Self::new(AES, label(256, &secret, name, &[], 32));
        (side(b"client in"), side(b"server in"))
    }
    /// The keys that follow these (section 6.1).
    pub fn next(&self) -> Self {
        let bits = self.suite.bits;
        let secret = label(bits, &self.secret, b"quic ku", &[], bits / 8);
        Self::with(self.suite, secret, self.header.clone())
    }
    /// The bytes that hide a part of a header (section 5.4).
    pub fn mask(&self, sample: &[u8; 16]) -> [u8; 5] {
        let mut out = [0; 5];
        match &*self.header {
            Cipher::ChaCha(key) => {
                let (count, nonce) = sample.split_at(4);
                let count = u32::from_le_bytes(count.try_into().unwrap());
                let block = chacha::chacha20_block(key, count, nonce.try_into().unwrap());
                out.copy_from_slice(&block[..5]);
            }
            Cipher::Aes(aes) => {
                let mut block = *sample;
                aes.encrypt_block(&mut block);
                out.copy_from_slice(&block[..5]);
            }
        }
        out
    }
    fn nonce(&self, number: u64) -> [u8; 12] {
        let mut nonce = self.iv;
        for (b, n) in nonce[4..].iter_mut().zip(number.to_be_bytes()) {
            *b ^= n;
        }
        nonce
    }
    /// Encrypt the payload of a packet, and return its tag.
    pub fn seal(&self, number: u64, header: &[u8], payload: &mut [u8]) -> [u8; 16] {
        self.cipher.seal(&self.nonce(number), header, payload)
    }
    /// Check and decrypt the payload of a packet with its tag. The result is
    /// the length without the tag.
    pub fn open(&self, number: u64, header: &[u8], payload: &mut [u8]) -> io::Result<usize> {
        self.cipher.open_slice(&self.nonce(number), header, payload)
    }
    /// How many packets one key may protect, and how many forged ones it may
    /// refuse (section 6.6).
    pub fn limits(&self) -> (u64, u64) {
        match self.suite.kind {
            Kind::ChaCha => (u64::MAX, 1 << 36),
            _ => (1 << 23, 1 << 52),
        }
    }
}
/// The tag of a Retry packet, which starts with everything before it, for a
/// client that sent its first packet to `id` (section 5.8).
pub fn retry_tag(id: &[u8], packet: &[u8]) -> [u8; 16] {
    const KEY: [u8; 16] = [
        0xbe, 0x0c, 0x69, 0x0b, 0x9f, 0x66, 0x57, 0x5a, 0x1d, 0x76, 0x6b, 0x54, 0xe3, 0x68, 0xc8,
        0x4e,
    ];
    const NONCE: [u8; 12] = [
        0x46, 0x15, 0x99, 0xd3, 0x5d, 0x63, 0x2b, 0xf2, 0x23, 0x98, 0x25, 0xbb,
    ];
    let whole = [&[id.len() as u8], id, packet].concat();
    Cipher::new(Kind::Aes128, &KEY).seal(&NONCE, &whole, &mut [])
}
/// Bytes that no one can guess.
pub fn random<const N: usize>() -> io::Result<[u8; N]> {
    super::random()
}
/// Whether two secrets are the same, in constant time.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    ct_eq(a, b)
}

/// The messages that arrived at one level, and the transcript.
#[derive(Default)]
pub(super) struct Flight {
    pub(super) log: Vec<u8>,
    waiting: Vec<u8>,
}
impl Flight {
    /// Add bytes that arrived. All of a level comes before the next one.
    pub(super) fn add(&mut self, level: Level, now: Level, data: &[u8]) -> io::Result<()> {
        ensure(level == now)?;
        self.waiting.extend(data);
        Ok(())
    }
    /// The next message, if all of it is there.
    pub(super) fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        let Some(n) = complete(&self.waiting)? else {
            return Ok(None);
        };
        ensure(self.log.len() + n <= LIMIT)?;
        Ok(Some(self.waiting.drain(..n).collect()))
    }
    /// Whether the last message was the end of what arrived, as it has to be
    /// where the keys change.
    pub(super) fn over(&self) -> io::Result<()> {
        ensure(self.waiting.is_empty())
    }
}
/// Both directions of the keys that come from one step of the schedule.
pub(super) fn pair(level: Level, own: &Traffic, theirs: &Traffic) -> Event {
    let keys = |traffic: &Traffic| Keys::new(traffic.suite, traffic.secret().to_vec());
    Event::Keys(level, Box::new((keys(own), keys(theirs))))
}
/// What the encrypted extensions of a server say: the protocol that it chose
/// and its transport parameters.
fn extensions(mut body: &[u8], offered: &[&[u8]]) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut list = vector(&mut body, 2)?;
    ensure(body.is_empty())?;
    let mut seen = Vec::new();
    let (mut protocol, mut parameters) = (None, None);
    while !list.is_empty() {
        let kind = number(&mut list, 2)? as u16;
        let mut value = vector(&mut list, 2)?;
        ensure(!seen.contains(&kind))?;
        seen.push(kind);
        match kind {
            0 if value.is_empty() => {}
            10 => {
                codes(&mut value)?;
                ensure(value.is_empty())?;
            }
            16 => protocol = Some(chosen(value, offered)?),
            PARAMETERS => parameters = Some(value.to_vec()),
            _ => return Err(invalid("unexpected encrypted extension")),
        }
    }
    // Sections 8.1 and 8.2: QUIC goes on with neither of them missing.
    let protocol = protocol.ok_or_else(|| invalid("the server chose no protocol"))?;
    let parameters = parameters.ok_or_else(|| invalid("missing transport parameters"))?;
    Ok((protocol, parameters))
}

enum Step {
    /// ServerHello, with the suite and the group of an earlier retry.
    Hello(Option<(Suite, Option<u16>)>),
    Extensions,
    Certificate,
    Verify(Vec<Vec<u8>>),
    Finished,
    Done,
}
/// What is left to do when a handshake is over: to pass over the session
/// tickets, which this client never uses.
pub struct Settled(Flight);
impl Side for Settled {
    fn read(&mut self, level: Level, data: &[u8]) -> io::Result<Vec<Event>> {
        self.0.add(level, Level::Application, data)?;
        while let Some(raw) = self.0.next()? {
            // A change of keys is not for TLS to say (section 6).
            if raw[0] != 4 {
                return Err(invalid("unexpected post-handshake message"));
            }
        }
        Ok(Vec::new())
    }
}

/// The client's side of a handshake.
pub struct Client<'a> {
    host: &'a [u8],
    settings: Settings<'a>,
    secrets: Secrets,
    flight: Flight,
    schedule: Option<Schedule>,
    requested: Option<Vec<u8>>,
    step: Step,
    protocol: Vec<u8>,
    key: Vec<u8>,
    settled: Settled,
}
impl<'a> Client<'a> {
    /// Start with a ClientHello, which carries this side's transport
    /// parameters.
    pub fn start(
        host: &'a [u8],
        settings: Settings<'a>,
        parameters: &[u8],
    ) -> io::Result<(Self, Vec<Event>)> {
        if settings.newest < Version::Tls13 {
            return Err(invalid("QUIC needs at least TLS version 1.3"));
        }
        let secrets = Secrets::new()?;
        let offer = Offer {
            host,
            protocols: settings.protocols,
            modern: true,
            older: false,
            settings: &settings,
            session: [0; 32],
            parameters: Some(parameters),
        };
        let hello = offer.message(&secrets, &random()?)?;
        let flight = Flight {
            log: hello.clone(),
            ..Flight::default()
        };
        let new = Self {
            host,
            settings,
            secrets,
            flight,
            schedule: None,
            requested: None,
            step: Step::Hello(None),
            protocol: Vec::new(),
            key: Vec::new(),
            settled: Settled(Flight::default()),
        };
        Ok((new, vec![Event::Send(Level::Initial, hello)]))
    }
    /// What goes on after the handshake.
    pub fn settled(self) -> Settled {
        self.settled
    }
    /// The protocol that the server chose.
    pub fn protocol(&self) -> &[u8] {
        &self.protocol
    }
    /// The public key of the server's certificate, as the DER of its
    /// SubjectPublicKeyInfo.
    pub fn public_key(&self) -> &[u8] {
        &self.key
    }
    fn hello(&mut self, raw: &[u8], events: &mut Vec<Event>) -> io::Result<()> {
        let settings = &self.settings;
        let Step::Hello(promised) = self.step else {
            return Err(invalid("unexpected ServerHello"));
        };
        self.flight.over()?;
        let reply = Reply::parse(&raw[4..])?;
        ensure(reply.modern() && allows(settings.suites, reply.suite))?;
        if reply.retries() {
            ensure(promised.is_none())?;
            let retry = retry_request(&reply, &[])?;
            ensure(retry.group.is_none_or(|g| allows(settings.groups, g)))?;
            let again = hello_again(&self.flight.log, &retry, &self.secrets)?;
            self.flight.log = retried(retry.suite.bits, &self.flight.log, raw, &again);
            self.step = Step::Hello(Some((retry.suite, retry.group)));
            events.push(Event::Send(Level::Initial, again));
            return Ok(());
        }
        let (suite, group, key) = server_hello(&reply, &[])?;
        ensure(kept(promised, suite, group, settings))?;
        let shared = self.secrets.shared(group, key)?;
        self.flight.log.extend(raw);
        let schedule = Schedule::new(suite, &shared, &self.flight.log);
        events.push(pair(Level::Handshake, &schedule.client, &schedule.server));
        self.schedule = Some(schedule);
        self.step = Step::Extensions;
        Ok(())
    }
    /// The last messages of the server, and the answer to them.
    fn finished(&mut self, raw: &[u8], events: &mut Vec<Event>) -> io::Result<()> {
        let schedule = self.schedule.as_ref().ok_or_else(|| invalid("no keys"))?;
        self.flight.over()?;
        let log = &mut self.flight.log;
        ensure(ct_eq(&raw[4..], &schedule.server.finished(log)))?;
        log.extend(raw);
        let (tx, rx) = schedule.application(log);
        let start = log.len();
        let requested = self.requested.take();
        respond(log, requested, self.settings.identity, &schedule.client)?;
        events.push(Event::Send(Level::Handshake, log[start..].to_vec()));
        events.push(pair(Level::Application, &tx, &rx));
        events.push(Event::Done);
        self.step = Step::Done;
        // Nothing needs the transcript or its secrets anymore.
        (self.flight, self.schedule) = (Flight::default(), None);
        Ok(())
    }
    fn message(&mut self, raw: Vec<u8>, events: &mut Vec<Event>) -> io::Result<()> {
        let unexpected = || invalid("unexpected handshake message");
        let body = &raw[4..];
        match (raw[0], std::mem::replace(&mut self.step, Step::Done)) {
            (2, step @ Step::Hello(_)) => {
                self.step = step;
                return self.hello(&raw, events);
            }
            (8, Step::Extensions) => {
                let (protocol, parameters) = extensions(body, self.settings.protocols)?;
                self.protocol = protocol;
                events.push(Event::Parameters(parameters));
                self.step = Step::Certificate;
            }
            (13, Step::Certificate) if self.requested.is_none() => {
                self.requested = Some(request(body)?);
                self.step = Step::Certificate;
            }
            (11, Step::Certificate) => self.step = Step::Verify(certificates(body)?),
            (15, Step::Verify(chain)) => {
                let bits = self.schedule.as_ref().map_or(256, |s| s.client.suite.bits);
                let (settings, log) = (&self.settings, &self.flight.log);
                #[cfg(not(target_os = "macos"))]
                let system;
                let judge = match settings.trust {
                    #[cfg(target_os = "macos")]
                    Trust::System => Judge::System,
                    #[cfg(not(target_os = "macos"))]
                    Trust::System => {
                        system = cert::anchors()?;
                        Judge::Roots(&system)
                    }
                    Trust::Only(named) => Judge::Roots(&named.0),
                    Trust::Anyone => Judge::Anyone,
                };
                self.key = proven(body, &chain, self.host, settings, judge, (bits, log))?;
                self.step = Step::Finished;
            }
            (20, Step::Finished) => {
                self.step = Step::Finished;
                return self.finished(&raw, events);
            }
            _ => return Err(unexpected()),
        }
        self.flight.log.extend(raw);
        Ok(())
    }
}
impl Side for Client<'_> {
    fn read(&mut self, level: Level, data: &[u8]) -> io::Result<Vec<Event>> {
        let now = match self.step {
            Step::Hello(_) => Level::Initial,
            Step::Done => return self.settled.read(level, data),
            _ => Level::Handshake,
        };
        self.flight.add(level, now, data)?;
        let mut events = Vec::new();
        while let Some(raw) = self.flight.next()? {
            self.message(raw, &mut events)?;
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        let digit = |b: u8| char::from(b).to_digit(16).unwrap() as u8;
        let pairs = digits.chunks(2);
        pairs.map(|p| digit(p[0]) << 4 | digit(p[1])).collect()
    }

    /// RFC 9001 appendix A.1.
    #[test]
    fn initial_keys() {
        let (client, server) = Keys::initial(&hex("8394c8f03e515708"));
        for (keys, secret, key, iv, header) in [
            (
                client,
                "c00cf151ca5be075ed0ebfb5c80323c42d6b7db67881289af4008f1f6c357aea",
                "1f369613dd76d5467730efcbe3b1a22d",
                "fa044b2f42a3fd3b46fb255c",
                "9f50449e04a0e810283a1e9933adedd2",
            ),
            (
                server,
                "3c199828fd139efd216c155ad844cc81fb82fa8d7446fa7d78be803acdda951b",
                "cf3a5331653c364c88f0f379b6067e37",
                "0ac1493ca1905853b0bba03e",
                "c206b8d9b9f0f37644430b490eeaa314",
            ),
        ] {
            assert_eq!(keys.secret, hex(secret));
            assert_eq!(label(256, &keys.secret, b"quic key", &[], 16), hex(key));
            assert_eq!(keys.iv[..], hex(iv));
            assert_eq!(label(256, &keys.secret, b"quic hp", &[], 16), hex(header));
        }
    }

    /// RFC 9001 appendix A.5.
    #[test]
    fn chacha_packet() {
        let secret = hex("9ac312a7f877468ebe69422748ad00a15443f18203a07d6060f688f30f21632b");
        let suite = MODERN[0];
        let keys = Keys::new(suite, secret);
        assert_eq!(keys.iv[..], hex("e0459b3474bdd0e44a41c144"));
        assert_eq!(
            label(256, &keys.secret, b"quic key", &[], 32),
            hex("c6d98ff3441c3fe1b2182094f69caa2ed4b716b65488960a7a984979fb23e1c8")
        );
        assert_eq!(
            label(256, &keys.secret, b"quic hp", &[], 32),
            hex("25a282b9e82f06f21f488917a4fc8f1b73573685608597d0efcb076b0ab7a7a4")
        );
        let next = keys.next();
        assert_eq!(
            next.secret,
            hex("1223504755036d556342ee9361d253421a826c9ecdf3c7148684b36b714881f9")
        );
        assert!(Arc::ptr_eq(&next.header, &keys.header));
        let mut payload = [1];
        let tag = keys.seal(654_360_564, &hex("4200bff4"), &mut payload);
        let mut sealed = [&payload[..], &tag].concat();
        assert_eq!(sealed, hex("655e5cd55c41f69080575d7999c25a5bfb"));
        let sample = sealed[1..].try_into().unwrap();
        assert_eq!(keys.mask(&sample)[..], hex("aefefe7d03"));
        let open = keys.open(654_360_564, &hex("4200bff4"), &mut sealed);
        assert_eq!((open.unwrap(), sealed[0]), (1, 1));
        let mut other = [&payload[..], &tag].concat();
        assert!(keys.open(7, &hex("4200bff4"), &mut other).is_err());
        assert!(keys.open(7, &[], &mut [0; 15]).is_err());
    }

    /// RFC 9001 appendix A.4.
    #[test]
    fn retry_packet() {
        let packet =
            hex("ff000000010008f067a5502a4262b5746f6b656e04a265ba2eff4d829058fb3f0f2496ba");
        let (start, tag) = packet.split_at(packet.len() - 16);
        assert_eq!(retry_tag(&hex("8394c8f03e515708"), start)[..], *tag);
    }
}
