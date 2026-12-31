//! ntp.conf(5): each line becomes commands, which the daemon carries out at
//! its start, or later when ntpq sends one.
//!
//! A line that makes no sense is skipped with a message, as the original
//! does, so that the clock is still kept. Two kinds of lines stop the start
//! instead, since the user would have less than the file asks for: one with a
//! word that this program knows and does not have, and a broken line about
//! access, interfaces, or keys. So does a file that cannot be read.
use crate::{access, clocks::{self, Device, Fudge, Kind}};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read},
    net::IpAddr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

const LIMIT: u64 = 64 * 1024;
/// ntp.conf(5) allows five levels of includefile.
const MAX_DEPTH: usize = 5;

/// A server, peer, or pool line.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Source {
    pub host: Vec<u8>,
    /// Ask name servers for this kind of address alone.
    pub v4: Option<bool>,
    pub port: u16,
    pub pool: bool,
    pub iburst: bool,
    pub burst: bool,
    pub prefer: bool,
    pub noselect: bool,
    pub truth: bool,
    pub version: u8,
    pub minpoll: i8,
    pub maxpoll: i8,
    pub key: u16,
    pub bias: f64,
    /// How Network Time Security protects what this server says.
    pub nts: Option<Security>,
    /// A reference clock, which is read here and is no server.
    pub clock: Option<Device>,
}
/// Where the keys for a server come from, and what is asked of it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Security {
    /// The port of the server that gives keys, whose host is the one of the line.
    pub port: u16,
    pub authorities: Option<PathBuf>,
    /// Take any certificate.
    pub anyone: bool,
    pub aead: Option<u16>,
}
/// One word of an nts line, and its value.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Secure {
    Serve(bool),
    Certificate(PathBuf),
    Key(PathBuf),
    Authorities(PathBuf),
    Cookies(PathBuf),
    Aead(u16),
    Suites(Vec<u16>),
    Groups(Vec<u16>),
}
impl Source {
    pub fn new(host: &[u8], pool: bool) -> Self {
        Self {
            host: host.to_vec(),
            v4: None,
            port: 123,
            pool,
            iburst: false,
            burst: false,
            prefer: false,
            noselect: false,
            truth: false,
            version: 4,
            minpoll: 6,
            maxpoll: 10,
            key: 0,
            bias: 0.0,
            nts: None,
            clock: None,
        }
    }
}

/// Whom a restrict line is about.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    Net(IpAddr, IpAddr),
    Source,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Interfaces {
    All,
    V4,
    V6,
    Wildcard,
    Name(OsString),
    Net(IpAddr, u8),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Listen {
    Listen,
    Ignore,
    Drop,
}
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Statistic {
    Loop,
    Peer,
    Raw,
    System,
    Protocol,
    /// What reference clocks said.
    Clock,
    /// What Network Time Security did, and the talks about its keys.
    Nts,
    NtsKeys,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Span {
    None,
    Pid,
    #[default]
    Day,
    Week,
    Month,
    Year,
    Age,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Generation {
    pub file: Option<OsString>,
    pub span: Option<Span>,
    pub link: Option<bool>,
    pub enable: Option<bool>,
}
/// Numbers that a line sets by name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Number {
    MinSane,
    MinClock,
    MaxClock,
    Floor,
    Ceiling,
    MaxDistance,
    MinDistance,
    Orphan,
    OrphanWait,
    Allan,
    Frequency,
    Panic,
    StepBack,
    StepForward,
    Stepout,
    LimitAverage,
    LimitBurst,
    LimitKod,
    MruMost,
    MruMemory,
    MruLeast,
    MruOldest,
    MruYoungest,
    Nonvolatile,
    Dscp,
    Files,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Switch {
    Auth,
    Calibrate,
    Kernel,
    Monitor,
    Ntp,
    Stats,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Counters {
    Peers,
    Keys,
    Control,
    Io,
    System,
    Timer,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Command {
    Source(Source),
    Fudge(Kind, u8, Fudge),
    Unpeer(Vec<u8>),
    Restrict(Target, u16),
    Unrestrict(Target, u16),
    Set(Number, f64),
    Keys(PathBuf),
    Trust(u16, u16),
    Control(u16),
    Drift(Option<PathBuf>),
    Leap(PathBuf),
    Log(PathBuf),
    Pid(PathBuf),
    StatsDir(OsString),
    Statistics(Statistic),
    Generation(Statistic, Generation),
    Interface(Listen, Interfaces),
    Variable(String, String, bool),
    Switch(Switch, bool),
    LogConfig(char, u16),
    Secure(Secure),
    Reset(Counters),
    /// Something to say, which changes nothing.
    Note(String),
    /// The line at this place was skipped.
    Lost(String),
}

/// What is wrong with a line.
#[derive(Debug, PartialEq)]
pub(super) enum Fault {
    /// Where the reader stopped, and at which word.
    Syntax(usize, String),
    /// The line asks for something that this program does not have.
    Lacking(String),
    /// The line is about access, interfaces, or keys and cannot be carried out.
    Unsafe(String),
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Syntax(column, word) if word.is_empty() => {
                write!(f, "column {column} syntax error, a word is missing")
            }
            Self::Syntax(column, word) => {
                write!(f, "column {column} syntax error at {}", bu_quote::locale(OsStr::new(word)))
            }
            Self::Lacking(text) | Self::Unsafe(text) => f.write_str(text),
        }
    }
}

/// The classes of messages, and the kinds in each, of a logconfig line.
const CLASSES: [&str; 4] = ["clock", "peer", "sys", "sync"];
const KINDS: [&str; 4] = ["info", "events", "statistics", "status"];
pub(super) const PEER_EVENTS: u16 = 1 << 5;
pub(super) const SYSTEM_EVENTS: u16 = 1 << 9;
pub(super) const CLOCK: u16 = 0xf;
fn messages(word: &str) -> Option<u16> {
    if word == "allall" {
        return Some(u16::MAX);
    }
    let kinds = |rest: &str| match rest {
        "all" => Some(0xf),
        _ => KINDS.iter().position(|k| *k == rest).map(|i| 1 << i),
    };
    if let Some(rest) = word.strip_prefix("all") {
        return match rest {
            "" => Some(u16::MAX),
            _ => kinds(rest).map(|bits| bits * 0x1111),
        };
    }
    let index = CLASSES.iter().position(|c| word.starts_with(c))?;
    kinds(&word[CLASSES[index].len()..]).map(|bits| bits << (index * 4))
}

struct Line<'a> {
    words: Vec<(usize, &'a [u8])>,
    at: usize,
    end: usize,
}
impl<'a> Line<'a> {
    /// Words end at blanks. Those in double quotes keep their blanks, and a
    /// parenthesis or an equals sign is a word of its own outside a path.
    fn new(text: &'a [u8]) -> Self {
        let mut words = Vec::new();
        let mut at = 0;
        while at < text.len() {
            let start = at;
            match text[at] {
                b'#' => break,
                b' ' | b'\t' | b'\r' => at += 1,
                b'"' => {
                    let rest = &text[at + 1..];
                    let len = rest.iter().position(|b| *b == b'"').unwrap_or(rest.len());
                    words.push((start + 1, &rest[..len]));
                    at += len + 2;
                }
                b'(' | b')' => {
                    at += 1;
                    words.push((start + 1, &text[start..at]));
                }
                _ => {
                    let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\r' | b'#' | b')');
                    let len = text[at..].iter().position(blank).unwrap_or(text.len() - at);
                    at += len;
                    words.push((start + 1, &text[start..at]));
                }
            }
        }
        Self { words, at: 0, end: text.len() + 1 }
    }
    fn next(&mut self) -> Option<&'a [u8]> {
        let word = self.words.get(self.at)?.1;
        self.at += 1;
        Some(word)
    }
    fn text(&mut self) -> Option<&'a str> {
        // Words that mean something are ASCII, so others match none of them.
        self.next().map(|w| std::str::from_utf8(w).unwrap_or("\u{fffd}"))
    }
    /// The last word that was read is wrong, or the one after it is missing.
    fn wrong(&self) -> Fault {
        match self.words.get(self.at.wrapping_sub(1)) {
            Some((column, word)) => Fault::Syntax(*column, String::from_utf8_lossy(word).into()),
            None => self.missing(),
        }
    }
    fn missing(&self) -> Fault {
        Fault::Syntax(self.end, String::new())
    }
    fn need(&mut self) -> Result<&'a [u8], Fault> {
        let missing = self.missing();
        self.next().ok_or(missing)
    }
    fn number(&mut self) -> Result<f64, Fault> {
        self.need()?;
        self.at -= 1;
        let value = self.text().and_then(|w| w.parse::<f64>().ok());
        value.filter(|v| v.is_finite()).ok_or_else(|| self.wrong())
    }
    fn whole(&mut self, least: i64, most: i64) -> Result<i64, Fault> {
        self.need()?;
        self.at -= 1;
        let value = self.text().and_then(|w| w.parse::<i64>().ok());
        value.filter(|v| (least..=most).contains(v)).ok_or_else(|| self.wrong())
    }
    fn path(&mut self) -> Result<PathBuf, Fault> {
        self.need().map(|w| PathBuf::from(OsStr::from_bytes(w)))
    }
    fn done(&mut self) -> Result<(), Fault> {
        match self.next() {
            None => Ok(()),
            Some(_) => Err(self.wrong()),
        }
    }
}

fn lacking(what: &str) -> Fault {
    Fault::Lacking(format!("{what} is not supported"))
}

/// The commands of one line. `includefile` is for the reader of files.
pub(super) fn line(text: &[u8]) -> Result<Vec<Command>, Fault> {
    let mut line = Line::new(text);
    let mut out = Vec::new();
    let Some(kind) = line.text() else {
        return Ok(out);
    };
    match kind {
        "server" | "pool" | "peer" | "refclock" => {
            out = vec![Command::Source(source(&mut line, kind)?)];
        }
        "fudge" => {
            let word = line.need()?;
            let device = legacy(word).ok_or_else(|| line.wrong())??;
            let mut fudge = Fudge::default();
            while let Some(word) = line.text() {
                if !fudged(&mut fudge, word, &mut line)? {
                    return Err(line.wrong());
                }
            }
            out.push(Command::Fudge(device.kind, device.unit, fudge));
        }
        "unpeer" => {
            let (_, host) = host(&mut line)?;
            let mut host = host.to_vec();
            if matches!(&host[..], b"clock" | b"refclock") {
                let mut device = Device::new(driver(&mut line)?, 0);
                if line.next() == Some(b"unit") {
                    device.unit = line.whole(0, 255)? as u8;
                }
                host = device.address().ip().to_string().into();
            }
            out.push(Command::Unpeer(host));
        }
        "restrict" | "unrestrict" => return restrict(&mut line, kind == "restrict"),
        "tos" | "tinker" | "limit" | "mru" => {
            loop {
                let Some(word) = line.text() else { break };
                if (kind, word) == ("tinker", "step") {
                    let both = parameter(kind, "stepfwd", &mut line)?;
                    let value = both.map_or(0.0, |(_, value)| value);
                    out.extend([Number::StepForward, Number::StepBack].map(|n| Command::Set(n, value)));
                    continue;
                }
                out.extend(parameter(kind, word, &mut line)?.map(|(n, v)| Command::Set(n, v)));
            }
            if out.is_empty() && line.words.len() == 1 {
                return Err(line.missing());
            }
        }
        "nonvolatile" => out.push(Command::Set(Number::Nonvolatile, line.number()?)),
        "dscp" => out.push(Command::Set(Number::Dscp, line.whole(0, 63)? as f64)),
        "rlimit" => {
            while let Some(word) = line.text() {
                match word {
                    "filenum" => {
                        out.push(Command::Set(Number::Files, line.whole(1, 1 << 30)? as f64));
                    }
                    // This program does not lock its memory, so there is no
                    // stack to set aside for that either.
                    "memlock" | "stacksize" => {
                        line.number()?;
                        out.push(Command::Note(format!("rlimit {word} ignored")));
                    }
                    _ => return Err(line.wrong()),
                }
            }
        }
        "keys" => {
            let file = line.path().map_err(|_| Fault::Unsafe("keys needs a file".into()))?;
            out.push(Command::Keys(file));
        }
        "trustedkey" => return trusted(&mut line),
        "controlkey" => {
            let key = line.whole(1, 65535);
            let key = key.map_err(|_| Fault::Unsafe("controlkey needs one from 1 to 65535".into()))?;
            out.push(Command::Control(key as u16));
        }
        "requestkey" => {
            line.need()?;
            out.push(Command::Note("requestkey has no effect: it was for ntpdc".into()));
        }
        "driftfile" => out.push(Command::Drift(line.path().ok())),
        "leapfile" => out.push(Command::Leap(line.path()?)),
        "logfile" => out.push(Command::Log(line.path()?)),
        "pidfile" => out.push(Command::Pid(line.path()?)),
        "statsdir" => out.push(Command::StatsDir(line.path()?.into())),
        "statistics" => {
            while let Some(word) = line.text() {
                out.push(Command::Statistics(statistic(word, &line)?));
            }
        }
        "filegen" => {
            let missing = line.missing();
            let word = line.text().ok_or(missing)?;
            let statistic = statistic(word, &line)?;
            out.push(Command::Generation(statistic, generation(&mut line)?));
        }
        "interface" | "nic" => return interface(&mut line, kind),
        "setvar" => {
            let rest = &text[line.words.get(1).ok_or_else(|| line.missing())?.0 - 1..];
            let rest = String::from_utf8_lossy(rest.split(|b| *b == b'#').next().unwrap_or_default());
            let rest = rest.trim();
            let (rest, default) = match rest.strip_suffix("default") {
                Some(start) if start.ends_with([' ', '\t']) => (start, true),
                _ => (rest, false),
            };
            let Some((name, value)) = variable(rest) else {
                line.at = 2;
                return Err(line.wrong());
            };
            out.push(Command::Variable(name, value, default));
            return Ok(out);
        }
        "enable" | "disable" => {
            while let Some(word) = line.text() {
                let switch = match word {
                    "auth" => Switch::Auth,
                    "kernel" => Switch::Kernel,
                    "monitor" => Switch::Monitor,
                    "ntp" => Switch::Ntp,
                    "stats" => Switch::Stats,
                    "bclient" => {
                        out.push(Command::Note("bclient has no effect".into()));
                        continue;
                    }
                    "calibrate" => Switch::Calibrate,
                    _ => return Err(line.wrong()),
                };
                out.push(Command::Switch(switch, kind == "enable"));
            }
        }
        "logconfig" => {
            while let Some(word) = line.text() {
                let sign = word.chars().next().filter(|c| "=+-".contains(*c));
                let name = word.trim_start_matches(['=', '+', '-']);
                let bits = messages(name).ok_or_else(|| line.wrong())?;
                out.push(Command::LogConfig(sign.unwrap_or('='), bits));
            }
        }
        "reset" => {
            while let Some(word) = line.text() {
                out.push(Command::Reset(match word {
                    "allpeers" => Counters::Peers,
                    "auth" => Counters::Keys,
                    "ctl" => Counters::Control,
                    "io" => Counters::Io,
                    "mem" => continue,
                    "sys" => Counters::System,
                    "timer" => Counters::Timer,
                    _ => return Err(line.wrong()),
                }));
            }
        }
        // Debian's ntpd is built without mDNS and has nothing to try.
        "mdnstries" => {
            line.number()?;
        }
        // The original takes these from older files, and does nothing.
        "broadcastclient" | "broadcastdelay" | "calldelay" | "discard" | "manycastserver" | "ttl"
        | "crypto" | "autokey" => {
            return Ok(vec![Command::Note(format!("{kind} has no effect"))]);
        }
        "phone" => return Err(lacking("a reference clock that is called by telephone")),
        "nts" => return secure(&mut line),
        "leapsmearinterval" => return Err(lacking("a smeared leap second")),
        _ => return Err(line.wrong()),
    }
    line.done()?;
    Ok(out)
}

/// NAME=VALUE, with blanks around the sign allowed.
pub(super) fn variable(text: &str) -> Option<(String, String)> {
    let (name, value) = text.split_once('=')?;
    let (name, value) = (name.trim(), value.trim());
    let good = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-');
    let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
    // Of what a value holds, a comma or a new line would end it for ntpq.
    let safe = value.bytes().all(|b| (0x20..0x7f).contains(&b) && !matches!(b, b',' | b'"'));
    (!name.is_empty() && name.bytes().all(good) && safe).then(|| (name.into(), value.into()))
}

fn statistic(word: &str, line: &Line<'_>) -> Result<Statistic, Fault> {
    Ok(match word {
        "loopstats" => Statistic::Loop,
        "peerstats" => Statistic::Peer,
        "rawstats" => Statistic::Raw,
        "sysstats" => Statistic::System,
        "protostats" => Statistic::Protocol,
        "clockstats" => Statistic::Clock,
        "ntsstats" => Statistic::Nts,
        "ntskestats" => Statistic::NtsKeys,
        "usestats" => return Err(lacking(word)),
        _ => return Err(line.wrong()),
    })
}

fn generation(line: &mut Line<'_>) -> Result<Generation, Fault> {
    let mut found = Generation::default();
    while let Some(word) = line.text() {
        match word {
            "file" => found.file = Some(line.path()?.into()),
            "type" => {
                let missing = line.missing();
                found.span = Some(match line.text().ok_or(missing)? {
                    "none" => Span::None,
                    "pid" => Span::Pid,
                    "day" => Span::Day,
                    "week" => Span::Week,
                    "month" => Span::Month,
                    "year" => Span::Year,
                    "age" => Span::Age,
                    _ => return Err(line.wrong()),
                });
            }
            "link" | "nolink" => found.link = Some(word == "link"),
            "enable" | "disable" => found.enable = Some(word == "enable"),
            _ => return Err(line.wrong()),
        }
    }
    Ok(found)
}

/// Without its line, ntpd would listen where the user does not want it to.
fn interface(line: &mut Line<'_>, kind: &str) -> Result<Vec<Command>, Fault> {
    let bad = |fault| Fault::Unsafe(format!("{kind}: {fault}"));
    let action = match line.need().map_err(bad)? {
        b"listen" => Listen::Listen,
        b"ignore" => Listen::Ignore,
        b"drop" => Listen::Drop,
        _ => return Err(bad(line.wrong())),
    };
    let which = interfaces(line.need().map_err(bad)?).ok_or_else(|| bad(line.wrong()))?;
    line.done().map_err(bad)?;
    Ok(vec![Command::Interface(action, which)])
}

pub(super) fn interfaces(word: &[u8]) -> Option<Interfaces> {
    Some(match word {
        b"all" => Interfaces::All,
        b"ipv4" => Interfaces::V4,
        b"ipv6" => Interfaces::V6,
        b"wildcard" => Interfaces::Wildcard,
        _ => match address(word) {
            Some(ip) => Interfaces::Net(ip, if ip.is_ipv4() { 32 } else { 128 }),
            None => match bu_inet::Cidr::parse(word) {
                Some(net) => Interfaces::Net(net.address(), net.prefix_len()),
                None if word.contains(&b'/') => return None,
                None => Interfaces::Name(OsStr::from_bytes(word).into()),
            },
        },
    })
}

/// An address in numbers, where an IPv6 one can be in brackets.
pub(super) fn address(word: &[u8]) -> Option<IpAddr> {
    let inner = word.strip_prefix(b"[").and_then(|w| w.strip_suffix(b"]"));
    bu_inet::parse_ip(inner.unwrap_or(word))
}

/// One name and value of the four lines that hold several. A value that the
/// program has no use for gives nothing.
fn parameter(kind: &str, word: &str, line: &mut Line<'_>) -> Result<Option<(Number, f64)>, Fault> {
    use Number::*;
    let sixteen = |line: &mut Line<'_>| line.whole(0, 16).map(|v| v as f64);
    let positive = |line: &mut Line<'_>| {
        let value = line.number()?;
        if value < 0.0 {
            return Err(line.wrong());
        }
        Ok(value)
    };
    let one = match (kind, word) {
        ("tos", "minsane") => (MinSane, line.whole(0, 1000)? as f64),
        ("tos", "minclock") => (MinClock, line.whole(1, 1000)? as f64),
        ("tos", "maxclock") => (MaxClock, line.whole(1, 1000)? as f64),
        ("tos", "floor") => (Floor, sixteen(line)?),
        ("tos", "ceiling") => (Ceiling, sixteen(line)?),
        ("tos", "orphan") => (Orphan, sixteen(line)?),
        ("tos", "orphanwait") => (OrphanWait, positive(line)?),
        ("tos", "maxdist") => (MaxDistance, positive(line)?),
        ("tos", "mindist") => (MinDistance, positive(line)?),
        ("tinker", "allan") => (Allan, line.whole(3, 17)? as f64),
        ("tinker", "freq") => (Frequency, line.number()?),
        ("tinker", "panic") => (Panic, positive(line)?),
        ("tinker", "stepback") => (StepBack, positive(line)?),
        ("tinker", "stepfwd") => (StepForward, positive(line)?),
        ("tinker", "stepout") => (Stepout, positive(line)?),
        ("tinker", "huffpuff" | "dispersion" | "tick") => {
            return Err(lacking(&format!("tinker {word}")));
        }
        ("limit", "average") => (LimitAverage, positive(line)?),
        ("limit", "burst") => (LimitBurst, line.whole(1, 1 << 20)? as f64),
        ("limit", "kod") => (LimitKod, positive(line)?),
        ("mru", "maxdepth") => (MruMost, line.whole(1, 1 << 24)? as f64),
        ("mru", "maxmem") => (MruMemory, line.whole(1, 1 << 21)? as f64),
        ("mru", "mindepth") => (MruLeast, line.whole(0, 1 << 24)? as f64),
        ("mru", "maxage") => (MruOldest, positive(line)?),
        ("mru", "minage") => (MruYoungest, positive(line)?),
        // How the memory grows is up to the allocator.
        ("mru", "initalloc" | "initmem" | "incalloc" | "incmem") => {
            line.number()?;
            return Ok(None);
        }
        _ => return Err(line.wrong()),
    };
    Ok(Some(one))
}

/// Numbers of keys and ranges of them: 1 2 (5 ... 9).
fn trusted(line: &mut Line<'_>) -> Result<Vec<Command>, Fault> {
    let bad = |_| Fault::Unsafe("trustedkey needs keys from 1 to 65535, or (FIRST ... LAST)".into());
    let mut out = Vec::new();
    while let Some(word) = line.next() {
        if word != b"(" {
            line.at -= 1;
            let key = line.whole(1, 65535).map_err(bad)? as u16;
            out.push(Command::Trust(key, key));
            continue;
        }
        let first = line.whole(1, 65535).map_err(bad)?;
        let dots = line.next() == Some(b"...");
        let last = line.whole(first, 65535).map_err(bad)?;
        if !dots || line.next() != Some(b")") {
            return Err(bad(line.missing()));
        }
        out.push(Command::Trust(first as u16, last as u16));
    }
    match out.is_empty() {
        true => Err(bad(line.missing())),
        false => Ok(out),
    }
}

fn restrict(line: &mut Line<'_>, on: bool) -> Result<Vec<Command>, Fault> {
    let bad = |line: &Line<'_>| Fault::Unsafe(format!("restrict: {}", line.wrong()));
    let mut v4 = None;
    let mut word = line.next();
    while let Some(b"-4" | b"-6") = word {
        v4 = Some(word == Some(b"-4"));
        word = line.next();
    }
    let host = word.ok_or_else(|| Fault::Unsafe("restrict needs an address".into()))?;
    let mut notes = Vec::new();
    let mut mask = None;
    let mut flags = 0;
    while let Some(word) = line.text() {
        match word {
            "mask" => mask = Some(line.next().and_then(address).ok_or_else(|| bad(line))?),
            "nopeer" | "notrap" => notes.push(Command::Note(format!(
                "restrict {word} has no effect: no host can become a peer or set a trap"
            ))),
            "mssntp" => return Err(lacking("restrict mssntp, with keys from Active Directory,")),
            _ => {
                let flag = access::FLAGS.iter().find(|(name, bit)| {
                    *name == word && bit & (access::SOURCE | access::INTERFACE) == 0
                });
                flags |= flag.ok_or_else(|| bad(line))?.1;
            }
        }
    }
    if on && flags & access::KOD != 0 && flags & access::LIMITED == 0 {
        notes.push(Command::Note("restrict kod does nothing without limited".into()));
    }
    let any = |v4: bool| -> IpAddr {
        if v4 { std::net::Ipv4Addr::UNSPECIFIED.into() } else { std::net::Ipv6Addr::UNSPECIFIED.into() }
    };
    let targets = if host == b"source" {
        vec![Target::Source]
    } else if host == b"default" {
        // Without -4 or -6 this is about both kinds.
        let all = [true, false].into_iter().filter(|kind| v4.is_none_or(|v4| v4 == *kind));
        all.map(|kind| Target::Net(any(kind), any(kind))).collect()
    } else if let Some(net) = bu_inet::Cidr::parse(host) {
        vec![Target::Net(net.address(), net.netmask())]
    } else {
        let addresses = match address(host) {
            Some(ip) => vec![ip],
            None => bu_inet::endpoints_of(host, 123, family(v4))
                .map_err(|e| {
                    let host = bu_quote::locale(OsStr::from_bytes(host));
                    Fault::Unsafe(format!("restrict: {host}: {}", bu_diag::file_error(&e)))
                })?
                .iter()
                .map(|a| a.ip())
                .collect(),
        };
        let one = |ip| Target::Net(ip, mask.unwrap_or(access::host_mask(ip)));
        addresses.into_iter().map(one).collect()
    };
    if let Some(Target::Net(ip, mask)) = targets.first() {
        if ip.is_ipv4() != mask.is_ipv4() {
            return Err(Fault::Unsafe("restrict: the mask is not of the address's kind".into()));
        }
    }
    let command = if on { Command::Restrict } else { Command::Unrestrict };
    notes.extend(targets.into_iter().map(|target| command(target, flags)));
    Ok(notes)
}

pub(super) fn family(v4: Option<bool>) -> bu_inet::Family {
    match v4 {
        None => bu_inet::Family::Any,
        Some(true) => bu_inet::Family::V4,
        Some(false) => bu_inet::Family::V6,
    }
}

/// The host of a server or unpeer line, and the kind of address before it.
fn host<'a>(line: &mut Line<'a>) -> Result<(Option<bool>, &'a [u8]), Fault> {
    let mut v4 = None;
    let mut host = line.need()?;
    while matches!(host, b"-4" | b"--ipv4" | b"-6" | b"--ipv6") {
        v4 = Some(host.ends_with(b"4"));
        host = line.need()?;
    }
    Ok((v4, host))
}

/// The driver of a reference clock, by its name.
fn driver(line: &mut Line<'_>) -> Result<Kind, Fault> {
    let missing = line.missing();
    let name = line.text().ok_or(missing)?;
    match Kind::named(name) {
        Some(kind) => Ok(kind),
        None if clocks::is_elsewhere(name) => Err(lacking(&format!("the driver {name}"))),
        None => Err(line.wrong()),
    }
}
/// Addresses of the form 127.127.TYPE.UNIT stand for reference clocks.
fn legacy(word: &[u8]) -> Option<Result<Device, Fault>> {
    match address(word)? {
        IpAddr::V4(ip) if ip.octets()[..2] == [127, 127] => {
            let [_, _, number, unit] = ip.octets();
            let kind = Kind::numbered(number);
            let none = || lacking(&format!("the driver with the number {number}"));
            Some(kind.map(|kind| Device::new(kind, unit)).ok_or_else(none))
        }
        _ => None,
    }
}
/// A word of a fudge line. False when it is none.
fn fudged(fudge: &mut Fudge, word: &str, line: &mut Line<'_>) -> Result<bool, Fault> {
    match word {
        "flag1" | "flag2" | "flag3" | "flag4" => {
            let which = usize::from(word.as_bytes()[4] - b'1');
            fudge.flags[which] = Some(line.whole(0, 1)? == 1);
        }
        "time1" => {
            let missing = line.missing();
            let value = line.text().ok_or(missing)?;
            if !fudge.time(value) {
                return Err(line.wrong());
            }
        }
        "time2" => fudge.second = Some(line.number()?),
        "stratum" => fudge.stratum = Some(line.whole(0, 15)? as u8),
        "refid" => {
            let text = line.need()?;
            let good = (1..=4).contains(&text.len()) && text.iter().all(u8::is_ascii_graphic);
            let mut four = [0; 4];
            four[..text.len().min(4)].copy_from_slice(&text[..text.len().min(4)]);
            fudge.refid = Some(good.then_some(four).ok_or_else(|| line.wrong())?);
        }
        _ => return Ok(false),
    }
    Ok(true)
}
/// A line about a reference clock, after its name.
fn reference(line: &mut Line<'_>, mut device: Device) -> Result<Source, Fault> {
    let mut found = Source::new(device.address().ip().to_string().as_bytes(), false);
    let mut most = None;
    while let Some(word) = line.text() {
        if fudged(&mut device.fudge, word, line)? {
            continue;
        }
        match word {
            "unit" => device.unit = line.whole(0, 255)? as u8,
            "mode" | "subtype" => device.mode = line.whole(0, u32::MAX.into())? as u32,
            "path" => device.path = Some(line.path()?),
            "ppspath" => device.pulses = Some(line.path()?),
            "baud" => device.baud = Some(line.whole(50, 4_000_000)? as u32),
            "minpoll" => found.minpoll = line.whole(0, 17)? as i8,
            "maxpoll" => most = Some(line.whole(0, 17)? as i8),
            "bias" => found.bias = line.number()?,
            "prefer" => found.prefer = true,
            "noselect" => found.noselect = true,
            "true" => found.truth = true,
            // A clock is read again and again at its start anyway.
            "iburst" | "burst" => {}
            _ => return Err(line.wrong()),
        }
    }
    device.check().map_err(Fault::Lacking)?;
    found.host = device.address().ip().to_string().into();
    // It costs nothing to read it often.
    found.maxpoll = most.unwrap_or(found.minpoll).max(found.minpoll);
    found.clock = Some(device);
    Ok(found)
}

fn source(line: &mut Line<'_>, kind: &str) -> Result<Source, Fault> {
    if kind == "refclock" {
        let device = Device::new(driver(line)?, 0);
        return reference(line, device);
    }
    let (v4, host) = host(line)?;
    if let Some(device) = legacy(host) {
        return reference(line, device?);
    }
    let (name, port) = named(host);
    let mut found = Source { v4, ..Source::new(name, kind == "pool") };
    let mut security =
        Security { port: port.unwrap_or(crate::nts::PORT), authorities: None, anyone: false, aead: None };
    let mut asked = None;
    while let Some(word) = line.text() {
        match word {
            "iburst" => found.iburst = true,
            "burst" => found.burst = true,
            "prefer" => found.prefer = true,
            "noselect" => found.noselect = true,
            "true" => found.truth = true,
            // What a pool's servers are anyway.
            "preempt" if found.pool => {}
            "minpoll" => found.minpoll = line.whole(0, 17)? as i8,
            "maxpoll" => found.maxpoll = line.whole(0, 17)? as i8,
            "version" => found.version = line.whole(1, 4)? as u8,
            "bias" => found.bias = line.number()?,
            "port" => found.port = line.whole(1, 65535)? as u16,
            "key" => {
                let key = line.whole(1, 65535);
                let key = key.map_err(|_| Fault::Unsafe("key needs one from 1 to 65535".into()))?;
                found.key = key as u16;
            }
            // Without its line, this server would be asked with no protection, or not at all.
            "nts" => {
                asked = Some(true);
            }
            "noval" => {
                security.anyone = true;
                asked = asked.or(Some(false));
            }
            "ca" => {
                let file = line.path().map_err(|_| Fault::Unsafe("ca needs a file".into()))?;
                security.authorities = Some(file);
                asked = asked.or(Some(false));
            }
            "aead" => {
                security.aead = Some(aead(line)?);
                asked = asked.or(Some(false));
            }
            "mode" | "path" | "ppspath" | "baud" | "flag1" | "flag2" | "flag3" | "flag4"
            | "time1" | "time2" | "stratum" | "refid" | "holdover" | "subtype" => {
                return Err(Fault::Unsafe(format!("{word} is for reference clocks alone")));
            }
            _ => return Err(line.wrong()),
        }
    }
    found.maxpoll = found.maxpoll.max(found.minpoll);
    match asked {
        Some(true) if found.key != 0 => {
            return Err(Fault::Unsafe("a server has nts or a key, and not both".into()));
        }
        Some(true) if found.version != 4 => {
            return Err(Fault::Unsafe("nts is for version 4 alone".into()));
        }
        Some(true) => found.nts = Some(security),
        Some(false) => {
            return Err(Fault::Unsafe("ca, aead, and noval need the word nts too".into()));
        }
        // The time comes from the port of the word port, and only keys from this one.
        None if port.is_some() => {
            return Err(Fault::Unsafe("HOST:PORT is for nts. Say port PORT instead".into()));
        }
        None => {}
    }
    Ok(found)
}
/// The name and the port of HOST:PORT, [ADDRESS]:PORT, or either without a port. An IPv6 address
/// without brackets has none.
fn named(word: &[u8]) -> (&[u8], Option<u16>) {
    let inner = word.strip_prefix(b"[").and_then(|h| h.strip_suffix(b"]"));
    if inner.is_some() || bu_inet::parse_ip(word).is_some() {
        return (inner.unwrap_or(word), None);
    }
    let parts = word.iter().rposition(|b| *b == b':').map(|at| (&word[..at], &word[at + 1..]));
    let port = parts.and_then(|(_, port)| std::str::from_utf8(port).ok()?.parse::<u16>().ok());
    match (parts, port.filter(|port| *port != 0)) {
        (Some((name, _)), Some(port)) => {
            let inner = name.strip_prefix(b"[").and_then(|h| h.strip_suffix(b"]"));
            (inner.unwrap_or(name), Some(port))
        }
        _ => (word, None),
    }
}

fn aead(line: &mut Line<'_>) -> Result<u16, Fault> {
    let word = line.text().unwrap_or_default();
    let found = crate::nts::AEADS.iter().find(|(name, _)| *name == word);
    found.map(|(_, id)| *id).ok_or_else(|| {
        let names = crate::nts::AEADS.map(|(name, _)| name);
        Fault::Unsafe(format!("aead needs {}, {}, or {}", names[0], names[1], names[2]))
    })
}
/// An nts line. What is wrong with it stops the start: without it, clients that count on this
/// server would get no keys, or servers would be trusted that the user does not want.
fn secure(line: &mut Line<'_>) -> Result<Vec<Command>, Fault> {
    let bad = |why: String| Fault::Unsafe(format!("nts: {why}"));
    let mut out = Vec::new();
    while let Some(word) = line.text() {
        let wrong = bad(line.wrong().to_string());
        let mut path = || line.path().map_err(|_| bad(format!("{word} needs a file")));
        out.push(Command::Secure(match word {
            "enable" | "disable" => Secure::Serve(word == "enable"),
            "cert" => Secure::Certificate(path()?),
            "key" => Secure::Key(path()?),
            "ca" => Secure::Authorities(path()?),
            "cookie" => Secure::Cookies(path()?),
            "aead" => Secure::Aead(aead(line)?),
            // RFC 8915 has no older one, and there is no newer one.
            "mintls" | "maxtls" => match line.next() {
                Some(b"TLS1.3") => continue,
                Some(b"TLS1.2") if word == "mintls" => continue,
                _ => return Err(bad(format!("{word}: only TLS1.3 is supported"))),
            },
            "tlsciphersuites" | "tlsecdhcurves" => {
                let list = line.next().unwrap_or_default();
                let one = |name: &[u8]| Some(bu_tls::names::modern_suites(name)?[0]);
                let found = match word {
                    "tlsciphersuites" => list.split(|b| *b == b':').map(one).collect(),
                    _ => bu_tls::names::groups(list).map(|(groups, _)| groups),
                };
                let found = found.filter(|all: &Vec<u16>| !all.is_empty());
                let found =
                    found.ok_or_else(|| bad(format!("{word}: a name is not known in the list")))?;
                if word == "tlsciphersuites" { Secure::Suites(found) } else { Secure::Groups(found) }
            }
            _ => return Err(wrong),
        }));
    }
    match out.is_empty() && line.words.len() == 1 {
        true => Err(bad(line.missing().to_string())),
        false => Ok(out),
    }
}

/// The commands of a file and of those that it includes, and then of the
/// folder ntp.d next to it. An error stops the start; `say` hears what does
/// not. Only a file that nobody `named` may be missing.
pub(super) fn load(
    path: &Path,
    named: bool,
    say: &mut dyn FnMut(String),
) -> io::Result<Vec<Command>> {
    let mut reader = Reader { say, budget: LIMIT, out: Vec::new() };
    let missing = || {
        let found = std::fs::metadata(path);
        let absent = [io::ErrorKind::NotFound, io::ErrorKind::NotADirectory];
        found.err().filter(|e| absent.contains(&e.kind()))
    };
    match missing().filter(|_| !named) {
        Some(e) => (reader.say)(unreadable(path, &e)),
        None => reader.include(path, 0)?,
    }
    let folder = path.with_file_name("ntp.d");
    if folder.is_dir() && folder != path {
        reader.include(&folder, 0)?;
    }
    Ok(reader.out)
}

fn unreadable(path: &Path, e: &io::Error) -> String {
    format!("cannot read {}: {}", bu_quote::locale(path.as_os_str()), bu_diag::file_error(e))
}

struct Reader<'a> {
    say: &'a mut dyn FnMut(String),
    budget: u64,
    out: Vec<Command>,
}
impl Reader<'_> {
    /// ntp.conf(5): a directory stands for its files with the extension .conf.
    /// Read them in the order of their names.
    fn include(&mut self, path: &Path, depth: usize) -> io::Result<()> {
        if !path.is_dir() {
            return self.file(path, depth);
        }
        let mut files = Vec::new();
        let fail = |e| io::Error::other(unreadable(path, &e));
        for entry in std::fs::read_dir(path).map_err(fail)? {
            let file = entry.map_err(fail)?.path();
            if file.extension() == Some(OsStr::new("conf")) && !file.is_dir() {
                files.push(file);
            }
        }
        files.sort();
        files.iter().try_for_each(|file| self.file(file, depth))
    }

    fn file(&mut self, path: &Path, depth: usize) -> io::Result<()> {
        let name = bu_quote::locale(path.as_os_str());
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| file.take(self.budget + 1).read_to_end(&mut bytes))
            .map_err(|e| io::Error::other(unreadable(path, &e)))?;
        self.budget = self
            .budget
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| io::Error::other("configuration exceeds 64 KiB"))?;
        for (index, body) in bytes.split(|&b| b == b'\n').enumerate() {
            let place = format!("{name} line {}", index + 1);
            let mut words = Line::new(body);
            if words.next() == Some(b"includefile") {
                let Ok(file) = words.path() else {
                    (self.say)(format!("{place}: {}", words.missing()));
                    self.out.push(Command::Lost(place));
                    continue;
                };
                if depth == MAX_DEPTH {
                    return Err(io::Error::other(format!("{place}: too many nested files")));
                }
                // A relative name starts at the including file's directory.
                let file = path.parent().unwrap_or(Path::new("")).join(file);
                self.include(&file, depth + 1)?;
                continue;
            }
            match line(body) {
                Ok(commands) => {
                    // One that has no effect at all is as good as skipped.
                    let idle = |command: &Command| matches!(command, Command::Note(_));
                    if !commands.is_empty() && commands.iter().all(idle) {
                        self.out.push(Command::Lost(place.clone()));
                    }
                    for command in commands {
                        match command {
                            Command::Note(text) => (self.say)(format!("{place}: {text}")),
                            command => self.out.push(command),
                        }
                    }
                }
                Err(fault @ Fault::Syntax(..)) => {
                    (self.say)(format!("{place}: {fault}, line skipped"));
                    self.out.push(Command::Lost(place));
                }
                Err(fault) => return Err(io::Error::other(format!("{place}: {fault}"))),
            }
        }
        Ok(())
    }
}

/// Where the kernel's DHCP client lists the NTP servers of option 42, one
/// `ntpserver ADDRESS` line each.
pub(super) const PNP: &str = "/proc/net/pnp";
/// The most servers that an offer is taken for.
const MOST: usize = 16;

/// The unicast servers DHCP offered. A list that is missing or cannot be read
/// offers none.
pub(super) fn dhcp(pnp: &Path) -> Vec<IpAddr> {
    let text = std::fs::read(pnp).unwrap_or_default();
    let mut found = Vec::new();
    for line in text.split(|&b| b == b'\n') {
        let host = line.strip_prefix(b"ntpserver ").and_then(|h| bu_inet::parse_ip(h.trim_ascii()));
        if let Some(ip) = host.filter(|ip| unicast(*ip)) {
            if found.len() < MOST && !found.contains(&ip) {
                found.push(ip);
            }
        }
    }
    found
}
pub(super) fn unicast(ip: IpAddr) -> bool {
    !(ip.is_unspecified() || ip.is_multicast() || matches!(ip, IpAddr::V4(v) if v.is_broadcast()))
}
