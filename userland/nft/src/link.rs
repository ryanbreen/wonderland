//! The way to the kernel: a socket of netlink(7), or in a test the transcript of one.
//!
//! BU_NETCFG_ROOT names the folder of a test. Its `kernel` file has what was asked and answered,
//! in the form that bu-netcfg's README describes, and its `etc` folder stands for /etc.
use crate::kernel::*;
use crate::wire::Messages;
use bu_sys::netcfg::{Channel, Netlink};
use std::io::{Error, ErrorKind, Result, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static RECORD: OnceLock<PathBuf> = OnceLock::new();

/// Append every exchange to a file. Only bcapture's helper asks for it.
pub fn record(path: PathBuf) {
    let _ = RECORD.set(path);
}

fn root() -> Option<PathBuf> {
    std::env::var_os("BU_NETCFG_ROOT").map(PathBuf::from)
}
pub fn is_replay() -> bool {
    root().is_some()
}
/// Where a file of the system is.
pub fn place(path: &str) -> String {
    match root() {
        Some(root) => root.join(path.trim_start_matches('/')).to_string_lossy().into_owned(),
        None => path.into(),
    }
}

/// What an error number of the kernel means. A test may run where these have other numbers.
pub fn reason(code: i32) -> String {
    match code {
        71 if is_replay() => "Protocol error".into(),
        75 if is_replay() => "Value too large for defined data type".into(),
        95 if is_replay() => "Operation not supported".into(),
        97 if is_replay() => "Address family not supported by protocol".into(),
        _ => bu_diag::file_error(&Error::from_raw_os_error(code)),
    }
}

/// Everything that goes to the kernel goes through `send`, and so does what -c allows.
pub struct Link {
    way: Way,
    /// Nothing may be changed.
    pub only_looks: bool,
}

enum Way {
    Live(Channel, Netlink),
    Replay { protocol: Netlink, told: Vec<Exchange>, waits: Option<Vec<u8>> },
}

struct Exchange {
    protocol: u32,
    request: Vec<u8>,
    answer: Vec<u8>,
    is_used: bool,
}

/// The exchanges of a transcript.
fn read(text: &str) -> Option<Vec<Exchange>> {
    let mut all: Vec<Exchange> = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        match words[..] {
            [">", protocol, request] => all.push(Exchange {
                protocol: protocol.parse().ok()?,
                request: bytes(request)?,
                answer: Vec::new(),
                is_used: false,
            }),
            ["<", answer] => all.last_mut()?.answer.extend(bytes(answer)?),
            _ => return None,
        }
    }
    Some(all)
}
fn bytes(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
    Some(digits.chunks(2).map(|p| p[0] << 4 | p.get(1).unwrap_or(&0)).collect())
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn append(path: &Path, text: &str) -> Result<()> {
    std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(text.as_bytes())
}
/// Write down the messages of a datagram, without the number of the socket that they came to.
fn note(path: &Path, datagram: &[u8]) -> Result<()> {
    let mut text = String::new();
    let mut rest = datagram;
    while let Some(message) = Messages(rest).next() {
        let length = (message.body.len() + 16).next_multiple_of(4).min(rest.len());
        let mut one = rest[..length].to_vec();
        one[12..16].fill(0);
        text += &format!("< {}\n", hex(&one));
        rest = &rest[length..];
    }
    append(path, &text)
}

/// The first and the last message of a transaction.
pub const BEGIN: u16 = 16;
pub const FINISH: u16 = 17;

/// The messages with nothing left in them that changes something. What reads counters and sets
/// them back only reads them, and a transaction loses its end: the kernel looks at such a one and
/// then forgets it.
fn harmless(messages: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(messages.len());
    let mut is_inside = false;
    let mut rest = messages;
    while let Some(message) = Messages(rest).next() {
        let length = (message.body.len() + 16).next_multiple_of(4).min(rest.len());
        let (one, after) = rest.split_at(length);
        rest = after;
        let kind = match message.kind {
            BEGIN => {
                is_inside = true;
                BEGIN
            }
            FINISH => {
                is_inside = false;
                continue;
            }
            kind if is_inside => kind,
            HOOKS => HOOKS,
            kind if kind & 0xff00 == TABLES => match kind & 0xff {
                RESET_RULE => TABLES | GET_RULE,
                RESET_OBJECT => TABLES | GET_OBJECT,
                RESET_ELEMENTS => TABLES | GET_ELEMENTS,
                GET_TABLE | GET_CHAIN | GET_RULE | GET_SET | GET_ELEMENTS | GET_GENERATION | GET_OBJECT | GET_FLOWTABLE => kind,
                _ => return Err(ErrorKind::PermissionDenied.into()),
            },
            _ => return Err(ErrorKind::PermissionDenied.into()),
        };
        let from = out.len();
        out.extend(one);
        out[from + 4..from + 6].copy_from_slice(&kind.to_ne_bytes());
    }
    Ok(out)
}

impl Link {
    pub fn open(protocol: Netlink) -> Result<Self> {
        Ok(Self { way: Way::open(protocol)?, only_looks: false })
    }
    pub fn reserve(&self, bytes: usize) {
        self.way.reserve(bytes);
    }
    pub fn send(&mut self, messages: &[u8]) -> Result<()> {
        if self.only_looks { self.way.send(&harmless(messages)?) } else { self.way.send(messages) }
    }
    /// Wait for the next datagram of the answer.
    pub fn answer(&mut self) -> Result<Vec<u8>> {
        self.way.next()
    }
    /// The next datagram of the answer, or None when nothing waits to be read.
    pub fn waiting(&mut self) -> Result<Option<Vec<u8>>> {
        self.way.waiting()
    }
}

impl Way {
    fn open(protocol: Netlink) -> Result<Self> {
        if let Some(root) = root() {
            let text = std::fs::read_to_string(root.join("kernel"))?;
            let told = read(&text).ok_or(ErrorKind::InvalidData)?;
            return Ok(Self::Replay { protocol, told, waits: None });
        }
        if !bu_sys::netcfg::answers(protocol) {
            return Err(ErrorKind::Unsupported.into());
        }
        Ok(Self::Live(Channel::open(protocol)?, protocol))
    }
    fn reserve(&self, bytes: usize) {
        if let Self::Live(channel, _) = self {
            channel.reserve(bytes);
        }
    }
    fn send(&mut self, messages: &[u8]) -> Result<()> {
        match self {
            Self::Live(channel, protocol) => {
                if let Some(path) = RECORD.get() {
                    append(path, &format!("> {} {}\n", *protocol as u32, hex(messages)))?;
                }
                channel.send(messages)
            }
            Self::Replay { protocol, told, waits } => {
                // What is asked again gets the next answer that was written down, or the last.
                let is_same = |e: &Exchange| e.protocol == *protocol as u32 && e.request == messages;
                let next = told.iter().position(|e| is_same(e) && !e.is_used);
                let found = next.or_else(|| told.iter().rposition(is_same));
                let Some(found) = found else {
                    return Err(Error::other("the transcript does not have this request"));
                };
                told[found].is_used = true;
                *waits = Some(told[found].answer.clone());
                Ok(())
            }
        }
    }
    fn next(&mut self) -> Result<Vec<u8>> {
        match self {
            Self::Live(channel, _) => {
                let datagram = channel.next()?;
                if let Some(path) = RECORD.get() {
                    note(path, &datagram)?;
                }
                Ok(datagram)
            }
            Self::Replay { waits, .. } => waits.take().ok_or(ErrorKind::UnexpectedEof.into()),
        }
    }
    fn waiting(&mut self) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Live(channel, _) => {
                let datagram = channel.waiting()?;
                if let (Some(path), Some(datagram)) = (RECORD.get(), &datagram) {
                    note(path, datagram)?;
                }
                Ok(datagram)
            }
            Self::Replay { waits, .. } => Ok(waits.take()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::message;

    /// With -c a reset only reads, a transaction has no end, and nothing else gets out.
    #[test]
    fn what_only_looks_changes_nothing() {
        let one = |kind: u16, body: &[u8]| message(kind, 1, 7, 0, 0, body);
        let sent = |all: &[Vec<u8>]| harmless(&all.concat()).map(|m| Messages(&m).map(|m| (m.kind, m.body.len())).collect::<Vec<_>>());
        for (reset, get) in [(RESET_RULE, GET_RULE), (RESET_OBJECT, GET_OBJECT), (RESET_ELEMENTS, GET_ELEMENTS)] {
            assert_eq!(sent(&[one(TABLES | reset, b"1234"), one(TABLES | GET_SET, b"")]).unwrap(), [(TABLES | get, 8), (TABLES | GET_SET, 4)]);
        }
        let new = one(TABLES | NEW_TABLE, b"1234");
        assert_eq!(sent(&[one(BEGIN, b""), new.clone(), one(FINISH, b"")]).unwrap(), [(BEGIN, 4), (TABLES | NEW_TABLE, 8)]);
        for kind in [NEW_TABLE, DELETE_TABLE, NEW_RULE, NEW_ELEMENTS, DELETE_OBJECT] {
            assert!(sent(&[one(TABLES | kind, b"")]).is_err());
        }
        assert!(sent(&[one(BEGIN, b""), new.clone(), one(FINISH, b""), new]).is_err());
    }
}
