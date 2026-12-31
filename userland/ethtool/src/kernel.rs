//! What the command asks the kernel, and what it says: the messages of the
//! family `ethtool` over generic netlink (the kernel's ethtool-netlink
//! document), or the older calls that `old` puts in their place.
use crate::json::{Json, Object};
use crate::{old, sets};
use bu_netcfg::kernel::{strerror, Attrs, KernelError, Message, Netlink, Request, DUMP};
use bu_netcfg::{refuse, Net, Result};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::rc::Rc;

/// The names of one of the kernel's string sets, by number.
pub type Names = Rc<Vec<Vec<u8>>>;
/// Flags of a request's header.
pub const COMPACT: u32 = 1;
pub const STATS: u32 = 4;
/// Requests, by the kernel's numbers.
pub mod cmd {
    pub const STRSET: u8 = 1;
    pub const LINKINFO: u8 = 2;
    pub const LINKINFO_SET: u8 = 3;
    pub const LINKMODES: u8 = 4;
    pub const LINKMODES_SET: u8 = 5;
    pub const LINKSTATE: u8 = 6;
    pub const DEBUG: u8 = 7;
    pub const DEBUG_SET: u8 = 8;
    pub const WOL: u8 = 9;
    pub const WOL_SET: u8 = 10;
    pub const FEATURES: u8 = 11;
    pub const FEATURES_SET: u8 = 12;
    pub const PRIVFLAGS: u8 = 13;
    pub const PRIVFLAGS_SET: u8 = 14;
    pub const RINGS: u8 = 15;
    pub const RINGS_SET: u8 = 16;
    pub const CHANNELS: u8 = 17;
    pub const CHANNELS_SET: u8 = 18;
    pub const COALESCE: u8 = 19;
    pub const COALESCE_SET: u8 = 20;
    pub const PAUSE: u8 = 21;
    pub const PAUSE_SET: u8 = 22;
    pub const EEE: u8 = 23;
    pub const EEE_SET: u8 = 24;
    pub const TSINFO: u8 = 25;
    pub const CABLE_TEST: u8 = 26;
    pub const CABLE_TDR: u8 = 27;
    pub const TUNNELS: u8 = 28;
    pub const FEC: u8 = 29;
    pub const FEC_SET: u8 = 30;
    pub const MODULE_EEPROM: u8 = 31;
    pub const STATISTICS: u8 = 32;
    pub const MODULE: u8 = 34;
    pub const MODULE_SET: u8 = 35;
    pub const PSE: u8 = 36;
    pub const PSE_SET: u8 = 37;
    pub const RSS: u8 = 38;
    pub const PLCA: u8 = 39;
    pub const PLCA_SET: u8 = 40;
    pub const PLCA_STATUS: u8 = 41;
    pub const MM: u8 = 42;
    pub const MM_SET: u8 = 43;
    pub const FLASH: u8 = 44;
    pub const PHYS: u8 = 45;
    pub const TSCONFIG: u8 = 46;
    pub const TSCONFIG_SET: u8 = 47;
}

/// One answer: which port it is about, and what it says.
pub struct Reply {
    pub dev: Vec<u8>,
    body: Vec<u8>,
}
impl Reply {
    /// Read a message of the family. The header of the statistics is their
    /// second attribute.
    pub fn of(message: &Message) -> Result<Self> {
        let body = message.body.get(4..).unwrap_or_default();
        let header = if message.body.first() == Some(&33) {
            2
        } else {
            1
        };
        let dev = Attrs::parse(body)?.nest(header)?.text(2);
        Ok(Self {
            dev: dev.unwrap_or_default().into(),
            body: body.into(),
        })
    }
    pub fn attrs(&self) -> Result<Attrs<'_>> {
        Attrs::parse(&self.body)
    }
}
/// A request without its header.
#[derive(Clone)]
pub struct Ask {
    pub cmd: u8,
    pub flags: u32,
    /// Its attributes, each with its number.
    pub attrs: Vec<u8>,
}
impl Ask {
    pub fn new(cmd: u8) -> Self {
        Self {
            cmd,
            flags: 0,
            attrs: vec![],
        }
    }
    pub fn flags(mut self, flags: u32) -> Self {
        self.flags |= flags;
        self
    }
    pub fn with(mut self, fill: impl FnOnce(&mut Request)) -> Self {
        let mut r = Request::new(0, 0, &[]);
        fill(&mut r);
        self.attrs.extend(r.message().body);
        self
    }
}
/// How a setting is put: attributes in the order that they were given.
pub fn put_u8(r: &mut Request, kind: u16, v: u8) {
    r.attr(kind, &[v]);
}

pub struct Tool<'a> {
    pub net: &'a mut Net,
    pub out: &'a mut dyn Write,
    pub json: bool,
    pub stats: bool,
    pub phy: Option<u32>,
    pub debug: u32,
    /// The option as it was typed, for messages about its arguments.
    pub option: String,
    pub dev: Vec<u8>,
    /// Whether the port is `*`: every one.
    pub all: bool,
    /// The family's number, and the requests that it takes; none on a kernel
    /// that has no such family, or with --disable-netlink.
    family: Option<Option<Family>>,
    sets: BTreeMap<u32, Names>,
    /// What the kernel said when it refused a list of names.
    unnamed: Option<Vec<u8>>,
    /// The objects of --json, once something was asked.
    pub list: Option<Vec<Json>>,
}
#[derive(Clone)]
struct Family {
    number: u16,
    requests: Vec<u8>,
    group: u32,
}
/// Why the kernel refused.
pub struct Fail(pub KernelError);
impl Fail {
    pub fn unsupported() -> Self {
        Self(KernelError {
            errno: 95,
            text: None,
            offset: None,
            dump: false,
        })
    }
    pub fn of(errno: i32) -> Self {
        Self(KernelError {
            errno,
            ..Self::unsupported().0
        })
    }
}
/// The lines that tell why the kernel refused a message.
pub fn refused(e: &KernelError) -> Vec<u8> {
    let mut text = vec![];
    if let Some(words) = &e.text {
        text.extend(b"netlink error: ");
        text.extend(words);
        if let Some(at) = e.offset {
            text.extend(format!(" (offset {at})").bytes())
        }
        text.push(b'\n')
    }
    text.extend(format!("netlink error: {}\n", strerror(e.errno)).bytes());
    text
}
impl<'a> Tool<'a> {
    pub fn new(net: &'a mut Net, out: &'a mut dyn Write) -> Self {
        Self {
            net,
            out,
            json: false,
            stats: false,
            phy: None,
            debug: 0,
            option: String::new(),
            dev: vec![],
            all: false,
            family: None,
            sets: BTreeMap::new(),
            unnamed: None,
            list: None,
        }
    }
    /// Use the older calls alone.
    pub fn disable_netlink(&mut self) {
        self.family = Some(None)
    }
    fn family(&mut self) -> Result<Option<Family>> {
        if let Some(f) = &self.family {
            return Ok(f.clone());
        }
        let family = if self.net.answers(Netlink::Generic) {
            self.net
                .family_details(b"ethtool")?
                .map(|details| -> Result<_> {
                    let a = Attrs::parse(&details)?;
                    // A family's requests are its attribute 6: in each, the number is 1.
                    let requests = a.nest(6)?.0.into_iter().filter_map(|(_, one)| {
                        Some(Attrs::parse(one).ok()?.u32(1)? as u8)
                    });
                    let group = a.nest(7)?.0.first().map(|g| g.1).unwrap_or_default();
                    Ok(Family {
                        number: a.u16(1).ok_or_else(bu_netcfg::invalid)?,
                        requests: requests.collect(),
                        group: Attrs::parse(group)?.u32(2).unwrap_or(0),
                    })
                })
                .transpose()?
        } else {
            None
        };
        self.family = Some(family.clone());
        Ok(family)
    }
    /// The kernel's own number for the family, when it takes this request. A kernel
    /// before the settings of time stamps says itself that it does not have them.
    fn takes(&mut self, cmd: u8) -> Result<Option<u16>> {
        let family = self.family()?;
        Ok(family
            .filter(|f| f.requests.contains(&cmd) || matches!(cmd, cmd::TSCONFIG | cmd::TSCONFIG_SET))
            .map(|f| f.number))
    }
    /// The family's number.
    pub fn number(&mut self) -> Result<Option<u16>> {
        Ok(self.family()?.map(|f| f.number))
    }
    /// Whether a request goes to the family. Where it does not, the older
    /// calls answer for those that `old` knows.
    pub fn has(&mut self, cmd: u8) -> Result<bool> {
        Ok(self.takes(cmd)?.is_some())
    }
    /// Refuse a command that has no older call.
    pub fn need(&mut self, cmd: u8) -> Result<()> {
        if self.has(cmd)? {
            return Ok(());
        }
        Err(refuse(
            "netlink interface initialization failed, subcommand not supported by ioctl\n",
            1,
        ))
    }
    /// Hear what the kernel tells of changes.
    pub fn listen(&mut self) -> Result<Option<bu_netcfg::kernel::Events>> {
        match self.family()? {
            Some(f) => self.net.listen(Netlink::Generic, &[f.group]).map(Some),
            None => Ok(None),
        }
    }
    /// Send a request about the port, or about every one.
    pub fn ask(&mut self, ask: Ask) -> Result<std::result::Result<Vec<Reply>, Fail>> {
        let dev = self.dev.clone();
        self.ask_of(&dev, self.all, ask)
    }
    /// The same about a port that is named.
    pub fn ask_of(
        &mut self,
        dev: &[u8],
        all: bool,
        ask: Ask,
    ) -> Result<std::result::Result<Vec<Reply>, Fail>> {
        self.send(if all { b"" } else { dev }, all, ask)
    }
    /// Ask for a list of what belongs to one port, or to all.
    pub fn list_of(
        &mut self,
        dev: &[u8],
        ask: Ask,
    ) -> Result<std::result::Result<Vec<Reply>, Fail>> {
        self.send(if self.all { b"" } else { dev }, true, ask)
    }
    fn send(
        &mut self,
        dev: &[u8],
        list: bool,
        ask: Ask,
    ) -> Result<std::result::Result<Vec<Reply>, Fail>> {
        if self.json {
            self.list.get_or_insert_default();
        }
        let Some(number) = self.takes(ask.cmd)? else {
            return old::answer(self, dev, &ask);
        };
        let phy = self.phy;
        let mut r = Request::new(number, if list { DUMP } else { 0 }, &[ask.cmd, 1, 0, 0]);
        let header = if ask.cmd == cmd::STATISTICS { 2 } else { 1 };
        r.nest(header, true, |h| {
            if !dev.is_empty() {
                h.name(2, dev);
            }
            if ask.flags != 0 {
                h.u32(3, ask.flags);
            }
            if let Some(phy) = phy {
                h.u32(4, phy);
            }
        });
        r.raw(&ask.attrs);
        if self.debug & 6 != 0 {
            self.trace("sent", ask.cmd, &r.clone().message().body)
        }
        let answer = self.net.ask(Netlink::Generic, r)?;
        for m in &answer.messages {
            if self.debug & 10 != 0 {
                let cmd = m.body.first().copied().unwrap_or(0);
                self.trace("received", cmd, &m.body)
            }
        }
        // What the kernel says about one port of a list does not name it.
        if let Some(text) = answer.warning.as_ref().filter(|_| !list) {
            self.say(&[b"netlink warning: ", &text[..], b"\n"].concat())
        }
        if let Some(e) = answer.error {
            return Ok(Err(Fail(e)));
        }
        let list: Result<Vec<_>> = answer
            .messages
            .iter()
            .filter(|m| m.kind == number)
            .map(Reply::of)
            .collect();
        list.map(Ok)
    }
    /// --debug: what was sent and received, on standard error.
    fn trace(&mut self, how: &str, cmd: u8, body: &[u8]) {
        let mut text = format!("{how} message {cmd} of ethtool, {} bytes\n", body.len());
        let hex = if how == "sent" { 4 } else { 8 };
        if self.debug & hex != 0 {
            for (i, row) in body.chunks(16).enumerate() {
                text.push_str(&format!("  {:04x} ", 16 * i));
                for b in row {
                    text.push_str(&format!(" {b:02x}"))
                }
                text.push('\n')
            }
        }
        self.say(text.as_bytes())
    }
    /// Write a message for the user, after what was printed before it.
    pub fn say(&mut self, text: &[u8]) {
        let _ = self.out.flush();
        let _ = io::stderr().lock().write_all(text);
    }
    /// The lines for a refusal, as --netlink errors are worded, or in words
    /// about the older call that failed.
    pub fn reason(&mut self, cmd: u8, fail: &Fail) -> Result<Vec<u8>> {
        let e = &fail.0;
        if !self.has(cmd)? {
            let why = strerror(e.errno);
            return Ok(format!("Cannot {}: {why}\n", old::what(cmd)).into());
        }
        Ok(refused(e))
    }
    pub fn refusal(&mut self, cmd: u8, fail: &Fail, status: u8) -> Result<io::Error> {
        Ok(refuse(self.reason(cmd, fail)?, status))
    }
    /// The answers, or the refusal with this exit status.
    pub fn get(&mut self, ask: Ask, status: u8) -> Result<Vec<Reply>> {
        let cmd = ask.cmd;
        match self.ask(ask)? {
            Ok(list) => Ok(list),
            Err(e) => Err(self.refusal(cmd, &e, status)?),
        }
    }
    /// One of the kernel's lists of names. Some are the port's own.
    pub fn names(&mut self, dev: Option<&[u8]>, set: u32) -> Result<Names> {
        if let Some(names) = self.sets.get(&set).filter(|_| dev.is_none()) {
            return Ok(names.clone());
        }
        let names = Rc::new(self.fetch(dev, set)?);
        if dev.is_none() {
            self.sets.insert(set, names.clone());
        }
        Ok(names)
    }
    /// The lines for the last list of names that the kernel refused, once.
    pub fn unnamed(&mut self) -> Option<Vec<u8>> {
        self.unnamed.take()
    }
    fn fetch(&mut self, dev: Option<&[u8]>, set: u32) -> Result<Vec<Vec<u8>>> {
        if !self.has(cmd::STRSET)? {
            return match (dev, sets::built_in(set)) {
                (None, Some(list)) => Ok(list.iter().map(|s| s.as_bytes().to_vec()).collect()),
                _ => {
                    let dev = dev.map_or_else(|| self.dev.clone(), Into::into);
                    old::strings(self, &dev, set).or_else(|_| Ok(vec![]))
                }
            };
        }
        // A set in the list of sets, by its number.
        let ask = Ask::new(cmd::STRSET).with(|r| {
            r.nest(2, true, |r| {
                r.nest(1, true, |r| {
                    r.u32(1, set);
                });
            });
        });
        let list = match self.ask_of(dev.unwrap_or_default(), false, ask)? {
            Ok(list) => list,
            Err(e) => {
                self.unnamed = Some(refused(&e.0));
                return Ok(vec![]);
            }
        };
        let mut names = vec![];
        for reply in &list {
            for (_, one) in reply.attrs()?.nest(2)?.0 {
                let one = Attrs::parse(one)?;
                if one.u32(1) != Some(set) {
                    continue;
                }
                for (_, string) in one.nest(3)?.0 {
                    let string = Attrs::parse(string)?;
                    let at = string.u32(1).unwrap_or(0) as usize;
                    if at < 1 << 16 {
                        if names.len() <= at {
                            names.resize(at + 1, vec![])
                        }
                        names[at] = string.text(2).unwrap_or_default().into()
                    }
                }
            }
        }
        Ok(names)
    }
    /// Read a set of bits, each with its name.
    pub fn bits(&mut self, dev: Option<&[u8]>, set: u32, data: &[u8]) -> Result<Bits> {
        let a = Attrs::parse(data)?;
        let mut bits = Bits {
            whole: a.get(1).is_some(),
            size: a.u32(2).unwrap_or(0),
            list: vec![],
        };
        if let Some(value) = a.get(4) {
            let names = self.names(dev, set)?;
            let mask = a.get(5).unwrap_or(value);
            let bit = |v: &[u8], i: u32| v.get(i as usize / 8).is_some_and(|b| b >> (i % 8) & 1 != 0);
            for index in 0..bits.size.min(8 * mask.len() as u32) {
                if bit(mask, index) {
                    bits.list.push(Bit {
                        index,
                        name: names.get(index as usize).cloned().unwrap_or_default(),
                        on: bit(value, index),
                    })
                }
            }
            return Ok(bits);
        }
        for (_, one) in a.nest(3)?.0 {
            let one = Attrs::parse(one)?;
            bits.list.push(Bit {
                index: one.u32(1).unwrap_or(0),
                name: one.text(2).unwrap_or_default().into(),
                on: bits.whole || one.get(3).is_some(),
            })
        }
        Ok(bits)
    }
    /// Print an object of --json with the others.
    pub fn emit(&mut self, object: Object) {
        self.list.get_or_insert_default().push(object.into())
    }
    /// End the output of --json.
    pub fn close(&mut self) -> Result<()> {
        if let Some(list) = self.list.take() {
            let mut text = vec![];
            Json::Array(list).print(&mut text, 0);
            text.push(b'\n');
            self.out.write_all(&text)?
        }
        Ok(())
    }
}
/// A bit that the kernel named.
#[derive(Clone, Debug)]
pub struct Bit {
    pub index: u32,
    pub name: Vec<u8>,
    pub on: bool,
}
#[derive(Clone, Debug, Default)]
pub struct Bits {
    /// A list of what is on, with nothing said of the others.
    pub whole: bool,
    pub size: u32,
    pub list: Vec<Bit>,
}
impl Bits {
    pub fn on(&self) -> impl Iterator<Item = &Bit> {
        self.list.iter().filter(|b| b.on)
    }
    pub fn has(&self, index: u32) -> bool {
        self.on().any(|b| b.index == index)
    }
}
/// Bits that a request sets.
pub enum Change {
    /// These bits by name, and nothing else.
    Named(Vec<(Vec<u8>, bool)>),
    /// Exactly the bits with these numbers.
    Exact(Vec<u32>),
    /// Exactly the bits with these names.
    ExactNames(Vec<Vec<u8>>),
    /// A value, and perhaps a mask, of 32-bit words.
    Value(Vec<u32>, Option<Vec<u32>>),
    /// The same for a set of a known size.
    Sized(u32, Vec<u32>, Vec<u32>),
}
impl Change {
    pub fn put(&self, r: &mut Request, kind: u16) {
        fn words(v: &[u32], n: usize) -> Vec<u8> {
            (0..n)
                .flat_map(|i| v.get(i).copied().unwrap_or(0).to_ne_bytes())
                .collect()
        }
        r.nest(kind, true, |r| match self {
            Self::Named(list) => {
                r.nest(3, true, |r| {
                    for (name, on) in list {
                        r.nest(1, true, |r| {
                            r.name(2, name);
                            if *on {
                                r.attr(3, b"");
                            }
                        });
                    }
                });
            }
            Self::Exact(list) => {
                r.attr(1, b"");
                r.nest(3, true, |r| {
                    for index in list {
                        r.nest(1, true, |r| {
                            r.u32(1, *index);
                        });
                    }
                });
            }
            Self::ExactNames(list) => {
                r.attr(1, b"");
                r.nest(3, true, |r| {
                    for name in list {
                        r.nest(1, true, |r| {
                            r.name(2, name);
                        });
                    }
                });
            }
            Self::Value(value, mask) => {
                let top = |v: &[u32]| {
                    let last = v.iter().rposition(|w| *w != 0);
                    last.map_or(0, |i| 32 * i as u32 + 32 - v[i].leading_zeros())
                };
                let size = top(value).max(mask.as_deref().map_or(0, top));
                let n = size.div_ceil(32) as usize;
                if mask.is_none() {
                    r.attr(1, b"");
                }
                r.u32(2, size);
                r.attr(4, &words(value, n));
                if let Some(mask) = mask {
                    r.attr(5, &words(mask, n));
                }
            }
            Self::Sized(size, value, mask) => {
                let n = size.div_ceil(32) as usize;
                r.u32(2, *size);
                r.attr(4, &words(value, n));
                r.attr(5, &words(mask, n));
            }
        });
    }
}
/// A number of 1, 2, 4, or 8 bytes.
pub fn number(data: Option<&[u8]>) -> Option<u64> {
    let data = data?;
    match data.len() {
        1 => Some(data[0].into()),
        2 => Some(u16::from_ne_bytes(data.try_into().ok()?).into()),
        4 => Some(u32::from_ne_bytes(data.try_into().ok()?).into()),
        8 => Some(u64::from_ne_bytes(data.try_into().ok()?)),
        _ => None,
    }
}
