//! ip xfrm: ip-xfrm(8), the states and policies of IPsec that the kernel keeps
//! (RFC 4301). The numbers and layouts are those of messages that the reference
//! sent, and of made-up ones that it showed.
use crate::args::*;
use crate::Ip;
use bu_netcfg::kernel::{Message, Netlink, Request};
use bu_netcfg::{refuse, Result};
use std::io;

mod monitor;
mod policy;
mod show;
mod state;

/// Kinds of messages.
mod kind {
    pub const NEW_STATE: u16 = 0x10;
    pub const DELETE_STATE: u16 = 0x11;
    pub const GET_STATE: u16 = 0x12;
    pub const NEW_POLICY: u16 = 0x13;
    pub const DELETE_POLICY: u16 = 0x14;
    pub const GET_POLICY: u16 = 0x15;
    pub const ALLOCATE: u16 = 0x16;
    pub const ACQUIRE: u16 = 0x17;
    pub const EXPIRE: u16 = 0x18;
    pub const UPDATE_POLICY: u16 = 0x19;
    pub const UPDATE_STATE: u16 = 0x1a;
    pub const EXPIRE_POLICY: u16 = 0x1b;
    pub const FLUSH_STATES: u16 = 0x1c;
    pub const FLUSH_POLICIES: u16 = 0x1d;
    pub const EVENT: u16 = 0x1e;
    pub const REPORT: u16 = 0x20;
    pub const GET_STATES_INFO: u16 = 0x23;
    pub const SET_POLICIES_INFO: u16 = 0x24;
    pub const GET_POLICIES_INFO: u16 = 0x25;
    pub const MAPPING: u16 = 0x26;
    pub const SET_DEFAULT: u16 = 0x27;
    pub const GET_DEFAULT: u16 = 0x28;
}
/// Kinds of attributes.
mod attr {
    pub const AUTH: u16 = 1;
    pub const CRYPT: u16 = 2;
    pub const COMP: u16 = 3;
    pub const ENCAP: u16 = 4;
    pub const TEMPLATES: u16 = 5;
    pub const STATE: u16 = 6;
    pub const POLICY: u16 = 7;
    pub const CONTEXT: u16 = 8;
    pub const REPLAY: u16 = 10;
    pub const SOURCE: u16 = 13;
    pub const CARE_OF: u16 = 14;
    pub const LAST_USED: u16 = 15;
    pub const POLICY_TYPE: u16 = 16;
    pub const AEAD: u16 = 18;
    pub const AUTH_CUT: u16 = 20;
    pub const MARK: u16 = 21;
    pub const PADDING: u16 = 22;
    pub const REPLAY_LONG: u16 = 23;
    pub const EXTRA_FLAGS: u16 = 24;
    pub const PROTOCOL: u16 = 25;
    pub const FILTER: u16 = 26;
    pub const OFFLOAD: u16 = 28;
    pub const OUTPUT_MARK: u16 = 29;
    pub const OUTPUT_MASK: u16 = 30;
    pub const INTERFACE: u16 = 31;
    pub const DIRECTION: u16 = 33;
}
/// struct xfrm_selector, by the first byte of each field.
mod sel {
    pub const TO: usize = 0;
    pub const FROM: usize = 16;
    pub const TO_PORT: usize = 32;
    pub const TO_PORT_MASK: usize = 34;
    pub const FROM_PORT: usize = 36;
    pub const FROM_PORT_MASK: usize = 38;
    pub const FAMILY: usize = 40;
    pub const TO_LENGTH: usize = 42;
    pub const FROM_LENGTH: usize = 43;
    pub const PROTOCOL: usize = 44;
    pub const DEVICE: usize = 48;
    pub const USER: usize = 52;
    pub const SIZE: usize = 56;
}
/// struct xfrm_id: the destination, the SPI, and the protocol.
mod id {
    pub const SPI: usize = 16;
    pub const PROTOCOL: usize = 20;
    pub const SIZE: usize = 24;
}
/// struct xfrm_usersa_info.
mod sa {
    pub const ID: usize = super::sel::SIZE;
    pub const FROM: usize = 80;
    pub const LIMITS: usize = 96;
    pub const USE: usize = 160;
    pub const STATS: usize = 192;
    pub const SEQUENCE: usize = 204;
    pub const REQUEST: usize = 208;
    pub const FAMILY: usize = 212;
    pub const MODE: usize = 214;
    pub const WINDOW: usize = 215;
    pub const FLAGS: usize = 216;
    pub const SIZE: usize = 224;
}
/// struct xfrm_userpolicy_info.
mod pol {
    pub const LIMITS: usize = super::sel::SIZE;
    pub const USE: usize = 120;
    pub const PRIORITY: usize = 152;
    pub const INDEX: usize = 156;
    pub const DIRECTION: usize = 160;
    pub const ACTION: usize = 161;
    pub const FLAGS: usize = 162;
    pub const SHARE: usize = 163;
    pub const SIZE: usize = 168;
}
/// struct xfrm_user_tmpl.
mod tmpl {
    pub const FAMILY: usize = 24;
    pub const FROM: usize = 28;
    pub const REQUEST: usize = 44;
    pub const MODE: usize = 48;
    pub const SHARE: usize = 49;
    pub const OPTIONAL: usize = 50;
    /// The masks of algorithms: to authenticate, to encrypt, and to compress.
    pub const MASKS: usize = 52;
    pub const SIZE: usize = 64;
}

const ESP: u8 = 50;
const AH: u8 = 51;
const COMP: u8 = 108;
const ROUTE2: u8 = 43;
const HAO: u8 = 60;
const PROTOCOLS: [(&str, u8); 5] = [
    ("esp", ESP),
    ("ah", AH),
    ("comp", COMP),
    ("route2", ROUTE2),
    ("hao", HAO),
];
const TRANSPORT: u8 = 0;
const TUNNEL: u8 = 1;
const ROUTE_OPTIMIZATION: u8 = 2;
const IN_TRIGGER: u8 = 3;
const BEET: u8 = 4;
const MODES: [(&str, u8); 5] = [
    ("transport", TRANSPORT),
    ("tunnel", TUNNEL),
    ("ro", ROUTE_OPTIMIZATION),
    ("in_trigger", IN_TRIGGER),
    ("beet", BEET),
];
const STATE_FLAGS: [(&str, u32); 8] = [
    ("noecn", 1),
    ("decap-dscp", 2),
    ("nopmtudisc", 4),
    ("wildrecv", 8),
    ("icmp", 0x10),
    ("af-unspec", 0x20),
    ("align4", 0x40),
    ("esn", ESN),
];
const ESN: u32 = 0x80;
const EXTRA_FLAGS: [(&str, u32); 2] = [("dont-encap-dscp", 1), ("oseq-may-wrap", 2)];
const POLICY_FLAGS: [(&str, u32); 2] = [("localok", 1), ("icmp", 2)];
const DIRECTIONS: [(&str, u8); 3] = [("in", 0), ("out", 1), ("fwd", 2)];
const POLICY_TYPES: [(&str, u8); 2] = [("main", 0), ("sub", 1)];
const ACTIONS: [(&str, u8); 2] = [("allow", 0), ("block", 1)];
const LEVELS: [(&str, u8); 2] = [("required", 0), ("use", 1)];
const ENCAPSULATIONS: [(&str, u16); 3] = [("espinudp", 2), ("espinudp-nonike", 1), ("espintcp", 7)];
const LIMITS: [&str; 8] = [
    "byte-soft",
    "byte-hard",
    "packet-soft",
    "packet-hard",
    "time-soft",
    "time-hard",
    "time-use-soft",
    "time-use-hard",
];

fn named<T: Copy>(list: &[(&str, T)], word: &[u8]) -> Option<T> {
    let found = list.iter().find(|(name, _)| name.as_bytes() == word);
    found.map(|(_, n)| *n)
}
fn name_of<'a, T: Copy + PartialEq>(list: &[(&'a str, T)], n: T) -> Option<&'a str> {
    list.iter().find(|(_, m)| *m == n).map(|(name, _)| *name)
}
fn named_or<T: Copy + PartialEq + ToString>(list: &[(&str, T)], n: T) -> String {
    name_of(list, n).map_or_else(|| n.to_string(), Into::into)
}
/// Refuse a combination of arguments, with status 1.
fn unfit(text: impl Into<String>) -> io::Error {
    refuse(text.into() + "\n", 1)
}
/// The value that should follow the options before.
fn required(what: &str) -> io::Error {
    let text = format!("Error: argument \"{what}\" is required");
    say(&[text.as_bytes()], 255)
}
fn unknown_word(word: &[u8]) -> io::Error {
    wrong(word, "unknown")
}
fn duplicate(option: &str, word: &[u8]) -> io::Error {
    once(&mut Some(()), option, word, ()).unwrap_err()
}
/// The same as `number`, of 64 bits.
fn long(word: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(word).ok()?;
    let (digits, radix) = match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        Some(rest) => (rest, 16),
        None if text.len() > 1 && text.starts_with('0') => (&text[1..], 8),
        None => (text, 10),
    };
    let fine = digits.starts_with(|c: char| c.is_ascii_hexdigit());
    u64::from_str_radix(digits, radix).ok().filter(|_| fine)
}
fn put(to: &mut [u8], at: usize, data: &[u8]) {
    to[at..at + data.len()].copy_from_slice(data)
}
fn half(b: &[u8], at: usize) -> u16 {
    u16::from_ne_bytes([b[at], b[at + 1]])
}
/// A number in the order of the network.
fn port(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}
fn word_at(b: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn network_word(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
/// An address of 16 bytes, of which IPv4 needs the first 4.
fn address_of(b: &[u8], at: usize, family: u16) -> &[u8] {
    let size = if family == u16::from(INET6) { 16 } else { 4 };
    &b[at..at + size]
}

/// A mark and its mask, as `mark MARK [mask MASK]` gives them.
fn mark(words: &mut Words) -> Result<(u32, Option<u32>)> {
    let word = words.value()?;
    let mark = number(word).ok_or_else(|| wrong(word, "MARK value is invalid\n"))?;
    Ok((mark, mask(words, "MASK")?))
}
fn mask(words: &mut Words, what: &str) -> Result<Option<u32>> {
    if words.peek() != Some(b"mask") {
        return Ok(None);
    }
    words.next();
    let word = words.value()?;
    let mask = number(word).ok_or_else(|| wrong(word, &format!("{what} value is invalid\n")))?;
    Ok(Some(mask))
}
fn put_mark(r: &mut Request, mark: Option<(u32, Option<u32>)>) {
    if let Some((mark, mask)) = mark {
        let mask = mask.unwrap_or(u32::MAX);
        r.attr(
            attr::MARK,
            &[mark.to_ne_bytes(), mask.to_ne_bytes()].concat(),
        );
    }
}
fn valid<T>(word: &[u8], what: &str, value: Option<T>) -> Result<T> {
    value.ok_or_else(|| wrong(word, &format!("{what} value is invalid")))
}
/// A number after the option of this name.
fn after(words: &mut Words, option: &str) -> Result<u32> {
    let word = words.value()?;
    let why = format!("value after \"{option}\" is invalid");
    number(word).ok_or_else(|| wrong(word, &why))
}
/// The flags that follow: names, or a number with 0x.
fn flags(words: &mut Words, names: &[(&str, u32)], most: u32) -> Result<u32> {
    // No word at all is another error than one that is no flag.
    words.peek().ok_or_else(incomplete)?;
    let mut all = 0;
    while let Some(word) = words.peek() {
        let n = named(names, word);
        let hex = || number(word).filter(|n| word.starts_with(b"0x") && *n <= most);
        match n.or_else(hex) {
            Some(n) => all |= n,
            None => break,
        }
        words.next();
    }
    Ok(all)
}
/// `limit WHAT VALUE`, in the place that it has among the eight limits.
fn limit(words: &mut Words, limits: &mut [u8]) -> Result<()> {
    let what = words.value()?;
    let at = LIMITS.iter().position(|l| l.as_bytes() == what);
    let at = valid(what, "LIMIT", at)?;
    let word = words.value()?;
    let why = format!("value after \"{}\" is invalid", LIMITS[at]);
    let n = long(word).ok_or_else(|| wrong(word, &why))?;
    put(limits, at * 8, &n.to_ne_bytes());
    Ok(())
}
/// No limit of bytes or packets, and none of time.
fn unlimited(limits: &mut [u8]) {
    limits[..32].fill(0xff)
}
/// The security context after `ctx`, for the one kind that the kernel has:
/// struct xfrm_user_sec_ctx.
fn context(words: &mut Words) -> Result<(u16, Vec<u8>)> {
    const HEADER: u16 = 8;
    let name = words.value()?;
    let length = u16::try_from(name.len()).ok().filter(|n| *n < 4096);
    let length = length.ok_or_else(|| wrong(name, "value after \"ctx\" is too long"))? + 1;
    let mut data = [(HEADER + length).to_ne_bytes(), HEADER.to_ne_bytes()].concat();
    data.extend([1, 1]);
    data.extend(length.to_ne_bytes());
    data.extend(name);
    data.push(0);
    Ok((attr::CONTEXT, data))
}

/// The states or templates that `src`, `dst`, `proto`, and `spi` choose.
#[derive(Clone, Default)]
struct Id {
    to: Option<Prefix>,
    from: Option<Prefix>,
    protocol: Option<u8>,
    spi: Option<u32>,
}
impl Id {
    const WORDS: [&'static [u8]; 4] = [b"src", b"dst", b"proto", b"spi"];
    fn starts(word: &[u8]) -> bool {
        Self::WORDS.contains(&word)
    }
    /// Read the words. Only a list goes without the protocol.
    fn read(words: &mut Words, family: u8, list: bool) -> Result<Self> {
        let mut id = Self::default();
        let mut last: &[u8] = b"";
        while let Some(key) = words.peek().filter(|w| Self::starts(w)) {
            words.next();
            last = words.value()?;
            match key {
                b"src" => id.from = Some(prefix(last, "src", family)?),
                b"dst" => id.to = Some(prefix(last, "dst", family)?),
                b"proto" => id.protocol = Some(protocol(last)?),
                _ => id.spi = Some(valid(last, "SPI", number(last))?),
            }
        }
        same_family(&id.from, &id.to, last)?;
        if list {
            return Ok(id);
        }
        let protocol = id.protocol.ok_or_else(|| required("XFRM-PROTO"))?;
        let name = named_or(&PROTOCOLS, protocol);
        match protocol {
            ROUTE2 | HAO if id.spi.is_some() => {
                let text = "\"spi\" is invalid with XFRM-PROTO value";
                Err(unfit(format!("{text} \"{name}\"")))
            }
            COMP if id.spi.is_some_and(|spi| spi > 0xffff) => {
                let text = "SPI value is too large with XFRM-PROTO value";
                Err(unfit(format!("{text} \"{name}\"")))
            }
            _ => Ok(id),
        }
    }
    fn family(&self) -> u8 {
        family_of(&self.from, &self.to)
    }
    /// struct xfrm_id.
    fn bytes(&self) -> Vec<u8> {
        let mut b = vec![0; id::SIZE];
        if let Some(to) = &self.to {
            put(&mut b, 0, &to.bytes)
        }
        put(&mut b, id::SPI, &self.spi.unwrap_or(0).to_be_bytes());
        b[id::PROTOCOL] = self.protocol.unwrap_or(0);
        b
    }
    fn source(&self) -> [u8; 16] {
        let mut b = [0; 16];
        if let Some(from) = &self.from {
            put(&mut b, 0, &from.bytes)
        }
        b
    }
}
/// An address after `option`, with or without the length of a prefix. One
/// that stands for all of them needs a family.
fn prefix(word: &[u8], option: &str, family: u8) -> Result<Prefix> {
    let prefix = Prefix::parse(word, family)?;
    if prefix.family == 0 {
        let why = format!("value after \"{option}\" has an unrecognized address family");
        return Err(wrong(word, &why));
    }
    Ok(prefix)
}
fn protocol(word: &[u8]) -> Result<u8> {
    valid(word, "XFRM-PROTO", named(&PROTOCOLS, word))
}
fn mode(words: &mut Words) -> Result<u8> {
    let word = words.value()?;
    valid(word, "MODE", named(&MODES, word))
}
/// The family of two addresses, or 0 without any.
fn family_of(from: &Option<Prefix>, to: &Option<Prefix>) -> u8 {
    let mut families = [from, to].into_iter().flatten().map(|p| p.family);
    families.find(|f| *f != 0).unwrap_or(0)
}
fn same_family(from: &Option<Prefix>, to: &Option<Prefix>, last: &[u8]) -> Result<()> {
    if let (Some(a), Some(b)) = (from, to) {
        if a.family != b.family && a.family != 0 && b.family != 0 {
            let why =
                "the same address family is required between values after \"src\" and \"dst\"";
            return Err(wrong(last, why));
        }
    }
    Ok(())
}

/// What a policy, or the inside of a state, is for.
#[derive(Clone, Default)]
struct Selector {
    to: Option<Prefix>,
    from: Option<Prefix>,
    device: Option<u32>,
    protocol: Option<u8>,
    /// The ports, or what stands in their place: type and code, or a key. Each
    /// has a mask, and without one it stands for any.
    from_port: Option<(u16, u16)>,
    to_port: Option<(u16, u16)>,
}
impl Selector {
    fn starts(word: &[u8]) -> bool {
        const WORDS: [&[u8]; 9] = [
            b"src", b"dst", b"dev", b"proto", b"sport", b"dport", b"type", b"code", b"key",
        ];
        WORDS.contains(&word)
    }
    fn family(&self) -> u8 {
        family_of(&self.from, &self.to)
    }
    /// struct xfrm_selector, of a family where the addresses have none.
    fn bytes(&self, family: u8) -> Vec<u8> {
        let mut b = vec![0; sel::SIZE];
        for (p, at, length) in [
            (&self.to, sel::TO, sel::TO_LENGTH),
            (&self.from, sel::FROM, sel::FROM_LENGTH),
        ] {
            if let Some(p) = p {
                put(&mut b, at, &p.bytes);
                b[length] = p.len;
            }
        }
        for (port, at, mask) in [
            (self.to_port, sel::TO_PORT, sel::TO_PORT_MASK),
            (self.from_port, sel::FROM_PORT, sel::FROM_PORT_MASK),
        ] {
            if let Some((port, bits)) = port {
                put(&mut b, at, &port.to_be_bytes());
                put(&mut b, mask, &bits.to_be_bytes());
            }
        }
        let family = [self.family(), family].into_iter().find(|f| *f != 0);
        put(
            &mut b,
            sel::FAMILY,
            &u16::from(family.unwrap_or(0)).to_ne_bytes(),
        );
        b[sel::PROTOCOL] = self.protocol.unwrap_or(0);
        put(&mut b, sel::DEVICE, &self.device.unwrap_or(0).to_ne_bytes());
        b
    }
    /// Whether the selector of a list has all that this one names. `within`
    /// leaves out one that is for more than that: a shorter prefix, or any port,
    /// type, code, or key.
    fn admits(&self, b: &[u8], within: bool) -> bool {
        let address = |p: &Option<Prefix>, at: usize, length: usize| {
            let family = half(b, sel::FAMILY);
            p.as_ref().is_none_or(|p| {
                same(&p.bytes, address_of(b, at, family), p.len) && (!within || b[length] >= p.len)
            })
        };
        let number = |n: Option<(u16, u16)>, at: usize, mask: usize| {
            n.is_none_or(|(n, bits)| port(b, at) == n && (!within || port(b, mask) == bits))
        };
        let family = self.family();
        (family == 0 || half(b, sel::FAMILY) == family.into())
            && address(&self.to, sel::TO, sel::TO_LENGTH)
            && address(&self.from, sel::FROM, sel::FROM_LENGTH)
            && self.device.is_none_or(|d| word_at(b, sel::DEVICE) == d)
            && self.protocol.is_none_or(|p| b[sel::PROTOCOL] == p)
            && number(self.from_port, sel::FROM_PORT, sel::FROM_PORT_MASK)
            && number(self.to_port, sel::TO_PORT, sel::TO_PORT_MASK)
    }
}

impl Ip<'_> {
    pub fn xfrm(&mut self, mut words: Words) -> Result<()> {
        const HELP: &str = "Usage: ip xfrm {state | policy | monitor} [COMMAND [ARGUMENT]...]
       ip xfrm {state | policy | monitor} help
";
        let object = words.next().unwrap_or(b"help");
        let is = |full: &str| !object.is_empty() && full.as_bytes().starts_with(object);
        if is("state") || object == b"sa" {
            self.states(words)
        } else if is("policy") {
            self.policies(words)
        } else if is("monitor") {
            self.watch_xfrm(words)
        } else {
            Err(refuse(HELP, 255))
        }
    }
    fn ask_xfrm(&mut self, request: Request) -> Result<Vec<Message>> {
        if !self.net.answers(Netlink::Xfrm) {
            return Err(unsupported());
        }
        self.net.ask(Netlink::Xfrm, request)?.check()
    }
    /// Delete what `list` finds until it finds nothing.
    fn delete_all(
        &mut self,
        mut list: impl FnMut(&mut Self) -> Result<Vec<Request>>,
    ) -> Result<()> {
        let loud = self.opt.stats > 1;
        let mut stuck = None;
        for round in 0.. {
            if loud {
                writeln!(self.w, "Delete-all round = {round}")?
            }
            let requests = list(self)?;
            if requests.is_empty() {
                break;
            }
            if let Some(e) = stuck {
                return Err(e);
            }
            if loud {
                writeln!(self.w, "Delete-all nlmsg count = {}", requests.len())?
            }
            // Another program, or the end of its time, can be first. But a
            // round that deletes nothing at all is not repeated for ever.
            let (mut some, mut gone) = (false, None);
            for r in requests {
                let answer = self.net.ask(Netlink::Xfrm, r)?;
                match &answer.error {
                    Some(e) if matches!(e.errno, 2 | 3) => gone = Some(e.refusal()),
                    _ => some = answer.check().map(|_| true)?,
                }
            }
            stuck = gone.filter(|_| !some)
        }
        if loud {
            writeln!(self.w, "Delete-all completed")?
        }
        Ok(())
    }
    /// The words that a selector is made of, as many as there are.
    fn selector(&mut self, words: &mut Words) -> Result<Selector> {
        let mut s = Selector::default();
        let mut last: &[u8] = b"";
        let (mut ports, mut kinds, mut key) = (false, false, false);
        while let Some(word) = words.peek().filter(|w| Selector::starts(w)) {
            words.next();
            last = words.value()?;
            let what = String::from_utf8_lossy(word).into_owned();
            let why = format!("value after \"{what}\" is invalid");
            let small = || number(last).and_then(|n| u16::try_from(n).ok());
            let bad = || wrong(last, &why);
            match word {
                b"src" => s.from = Some(prefix(last, "src", self.opt.family)?),
                b"dst" => s.to = Some(prefix(last, "dst", self.opt.family)?),
                b"dev" => s.device = Some(self.index(last)?),
                b"proto" => s.protocol = Some(valid(last, "PROTO", self.protocol_number(last)?)?),
                b"sport" | b"dport" => {
                    ports = true;
                    // Port 0 stands for any port.
                    let port = small().ok_or_else(bad)?;
                    let port = Some((port, if port == 0 { 0 } else { u16::MAX }));
                    *(if word == b"sport" {
                        &mut s.from_port
                    } else {
                        &mut s.to_port
                    }) = port
                }
                b"type" | b"code" => {
                    kinds = true;
                    let n = small().filter(|n| *n < 256).ok_or_else(bad)?;
                    let n = Some((n, u16::MAX));
                    *(if word == b"type" {
                        &mut s.from_port
                    } else {
                        &mut s.to_port
                    }) = n
                }
                _ => {
                    key = true;
                    // Four numbers with dots, as an address has them.
                    let n = if last.contains(&b'.') {
                        let read = Prefix::address(last, INET).ok();
                        let text = [
                            b"Error: an IP address is expected rather than \"",
                            last,
                            b"\"",
                        ];
                        let read = read.ok_or_else(|| say(&text, 1))?;
                        Some(network_word(&read.bytes, 0))
                    } else {
                        number(last)
                    };
                    let n = n.ok_or_else(|| say(&[why.as_bytes()], 255))?;
                    s.from_port = Some(((n >> 16) as u16, u16::MAX));
                    s.to_port = Some((n as u16, u16::MAX))
                }
            }
        }
        same_family(&s.from, &s.to, last)?;
        let p = s.protocol.unwrap_or(0);
        let wrong = match p {
            _ if ports && !matches!(p, 0 | 6 | 17 | 33 | 132) => "\"sport\" and \"dport\" are",
            _ if kinds && !matches!(p, 1 | 58 | 135) => "\"type\" and \"code\" are",
            _ if key && p != 47 => "\"key\" is",
            _ => return Ok(s),
        };
        let name = self.protocol_name(p)?;
        Err(unfit(format!(
            "{wrong} invalid with PROTO value \"{name}\""
        )))
    }
    /// The names of protocols(5), and those that a selector needs when this
    /// host has no such file.
    fn protocols(&mut self) -> Result<Vec<(String, u32)>> {
        const KNOWN: &str = "ip 0\nicmp 1\ntcp 6\nudp 17\ndccp 33\nipv6-route 43\ngre 47\nesp 50\n\
                             ah 51\nipv6-icmp 58\nipv6-opts 60\nipcomp 108\nsctp 132\n\
                             mobility-header 135";
        let text = match std::fs::read(self.net.root.join("etc/protocols")) {
            Ok(text) => String::from_utf8_lossy(&text).into_owned(),
            Err(_) => KNOWN.into(),
        };
        let mut list = vec![];
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("");
            let words: Vec<_> = line.split_whitespace().collect();
            let Some(n) = words.get(1).and_then(|n| n.parse().ok()) else {
                continue;
            };
            let names = words.iter().enumerate().filter(|(at, _)| *at != 1);
            list.extend(names.map(|(_, name)| (name.to_string(), n)))
        }
        Ok(list)
    }
    /// A protocol of IP by its name or number, if it fits its field.
    fn protocol_number(&mut self, word: &[u8]) -> Result<Option<u8>> {
        let list = self.protocols()?;
        let named = list.iter().find(|(name, _)| name.as_bytes() == word);
        let n = named.map(|(_, n)| *n).or_else(|| number(word));
        Ok(n.and_then(|n| u8::try_from(n).ok()))
    }
    fn protocol_name(&mut self, n: u8) -> Result<String> {
        let list = self.protocols()?;
        let named = list.into_iter().find(|(_, m)| *m == n.into());
        Ok(named.map_or_else(|| n.to_string(), |(name, _)| name))
    }
    /// Print one record, and with -oneline on one line.
    fn print_xfrm(&mut self, text: &str) -> Result<()> {
        if !self.opt.oneline {
            return self.w.write_all(text.as_bytes());
        }
        let text = text.replace('\n', "\\");
        writeln!(self.w, "{text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selector_for_more_packets_is_not_within_another() {
        const ANY: Option<(u16, u16)> = Some((0, 0));
        const ZERO: Option<(u16, u16)> = Some((0, u16::MAX));
        let of = |from: &str, ports| Selector {
            from: Some(Prefix::parse(from.as_bytes(), 0).unwrap()),
            from_port: ports,
            ..Selector::default()
        };
        // Whether a list shows the policy, and whether deleteall deletes it.
        for (wanted, policy, shown, deleted) in [
            (("10.0.0.0/8", ZERO), ("10.0.0.0/8", ZERO), true, true),
            (("10.0.0.0/8", ZERO), ("10.0.0.0/8", None), true, false),
            (("10.0.0.0/8", ANY), ("10.0.0.0/8", None), true, true),
            (
                ("10.0.0.0/8", ANY),
                ("10.0.0.0/8", Some((80, u16::MAX))),
                false,
                false,
            ),
            (("10.0.0.0/8", None), ("10.0.0.0/8", ZERO), true, true),
            (("10.0.0.0/8", None), ("10.0.0.0/24", None), true, true),
            (("10.0.0.0/24", None), ("10.0.0.0/8", None), true, false),
        ] {
            let b = of(policy.0, policy.1).bytes(INET);
            let wanted = of(wanted.0, wanted.1);
            assert_eq!(wanted.admits(&b, false), shown, "{policy:?}");
            assert_eq!(wanted.admits(&b, true), deleted, "{policy:?}");
        }
    }

    #[test]
    fn numbers_of_64_bits() {
        let read = |s: &str| long(s.as_bytes());
        assert_eq!(read("0x10"), Some(16));
        assert_eq!(read("010"), Some(8));
        assert_eq!(read("18446744073709551615"), Some(u64::MAX));
        for bad in ["", "+1", "0x", "0x+1", "18446744073709551616", "1k"] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
