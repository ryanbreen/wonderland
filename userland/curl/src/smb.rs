//! smb:// and smbs://, with the dialect NT LM 0.12 of SMB 1, as Microsoft publishes it in
//! [MS-CIFS] and [MS-SMB]. The path of a URL is a share, and a file in it. The sections
//! named here are those of [MS-CIFS].
use super::{
    body::Cursor,
    meter,
    output::{How, BEYOND},
    split,
    talk::{clean, failed, told, unheard, Talk, WEIRD},
    trace,
    transfer::{sending, Counted, Try, TIME},
    Error, Result,
};
use bu_http::{url::Url, Paced};
use bu_ntlm::{prove, Challenge, Login};
use std::{
    cell::Cell,
    io::{self, Write},
    ops::Range,
};

/// The commands (section 2.2.2.1).
pub(crate) const CLOSE: u8 = 0x04;
pub(crate) const READ: u8 = 0x2e;
const WRITE: u8 = 0x2f;
pub(crate) const UNTREE: u8 = 0x71;
pub(crate) const NEGOTIATE: u8 = 0x72;
pub(crate) const SETUP: u8 = 0x73;
pub(crate) const TREE: u8 = 0x75;
pub(crate) const OPEN: u8 = 0xa2;

/// How long a header is, before the count of the words (section 2.2.3.1).
const HEAD: usize = 32;
/// Flags of a header: the names of files can have either case, and need no change.
const FLAGS: u8 = 0x18;
/// More of them: long names, errors as NT has them, and text in UTF-16.
const LONG: u16 = 0x0041;
const NT: u16 = 0x4000;
const WIDE: u16 = 0x8000;
/// What a server can do (section 2.2.4.52.2, and the same of [MS-SMB]).
const UNICODE: u32 = 0x0004;
const LARGE_FILES: u32 = 0x0008;
const LARGE_READ: u32 = 0x4000;
const LARGE_WRITE: u32 = 0x8000;

/// The most bytes of a file in one message, and the largest message that this side takes.
const PIECE: usize = 0x8000;
const ROOM: u16 = 0x9000;

const DENIED: Error = (67, "Login denied");
const LOST: Error = (56, "Failure when receiving data from the peer");
const UNSENT: Error = (25, "Upload failed (at start/before it took off)");

/// Why a server refuses something.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    /// The user may not do that.
    Access,
    Other,
}
impl Fault {
    /// Read the status of a reply, which is a class and a code (section 2.2.2.4), or one
    /// of NT.
    fn read(status: [u8; 4], nt: bool) -> Option<Self> {
        const DENIED: u32 = 0xc000_0022;
        let whole = u32::from_le_bytes(status);
        let access = match nt {
            true => whole == DENIED,
            false => matches!((status[0], status[2], status[3]), (1, 5, 0)),
        };
        match (whole, access) {
            (0, _) => None,
            (_, true) => Some(Self::Access),
            // A warning of NT comes with what the client asked for.
            _ if nt && whole >> 30 < 3 => None,
            _ => Some(Self::Other),
        }
    }
}

/// The numbers and the text of a message, as it grows.
struct Ask {
    command: u8,
    /// Whether its text is in UTF-16.
    wide: bool,
    words: Vec<u8>,
    data: Vec<u8>,
}
impl Ask {
    fn new(command: u8, wide: bool, words: &[&[u8]]) -> Self {
        Self {
            command,
            wide,
            words: words.concat(),
            data: Vec::new(),
        }
    }
    /// Add a text with its end. In UTF-16 it starts at an even place.
    fn text(mut self, text: &[u8]) -> Self {
        if !self.wide {
            self.data.extend([text, b"\0"].concat());
            return self;
        }
        let before = HEAD + 1 + self.words.len() + 2 + self.data.len();
        if before % 2 == 1 {
            self.data.push(0);
        }
        let text = String::from_utf8_lossy(text);
        let units = text.encode_utf16().chain([0]);
        self.data.extend(units.flat_map(u16::to_le_bytes));
        self
    }
}
/// Whether a name needs UTF-16. The character set of a server for the others is unknown, so
/// a name with bytes that are no UTF-8 goes out as the user has it.
fn foreign(text: &[u8]) -> bool {
    !text.is_ascii() && std::str::from_utf8(text).is_ok()
}

/// What came back.
struct Reply {
    bytes: Vec<u8>,
    fault: Option<Fault>,
}
impl Reply {
    fn read(bytes: Vec<u8>, command: u8) -> Option<Self> {
        let count = usize::from(*bytes.get(HEAD)?);
        let ours = bytes.starts_with(b"\xffSMB") && bytes[4] == command && bytes[9] & 0x80 != 0;
        if !ours || bytes.len() < HEAD + 1 + 2 * count {
            return None;
        }
        let nt = u16::from_le_bytes([bytes[10], bytes[11]]) & NT != 0;
        let fault = Fault::read(bytes[5..9].try_into().ok()?, nt);
        Some(Self { bytes, fault })
    }
    fn words(&self) -> &[u8] {
        &self.bytes[HEAD + 1..][..2 * usize::from(self.bytes[HEAD])]
    }
    fn number<const N: usize>(&self, at: usize) -> Result<[u8; N]> {
        let bytes = self.words().get(at..at + N);
        bytes.and_then(|b| b.try_into().ok()).ok_or(WEIRD)
    }
    fn word(&self, at: usize) -> Result<u16> {
        self.number(at).map(u16::from_le_bytes)
    }
    /// Two bytes of the header: the number of the share, or that of the user.
    fn mark(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]])
    }
    /// What follows the words and its length.
    fn data(&self) -> &[u8] {
        let start = HEAD + 1 + self.words().len() + 2;
        self.bytes.get(start..).unwrap_or_default()
    }
}

struct Session {
    talk: Talk,
    user: u16,
    share: u16,
    /// What the server can do, and the largest message that it takes.
    able: u32,
    room: usize,
    /// The bytes that went out.
    asked: u64,
    /// Room for a message, which the next one uses again.
    spare: Vec<u8>,
}
impl Session {
    fn ask(&mut self, ask: Ask) -> Result<Reply> {
        let command = ask.command;
        self.send(ask, &[])?;
        self.hear(command)
    }
    /// Send a message, with the bytes of a file at its end.
    fn send(&mut self, ask: Ask, body: &[u8]) -> Result<()> {
        let flags = LONG | if ask.wide { WIDE } else { 0 };
        let process = std::process::id().to_le_bytes();
        let size = ((ask.data.len() + body.len()) as u16).to_le_bytes();
        let length = HEAD + 1 + ask.words.len() + 2 + ask.data.len() + body.len();
        let count = [(ask.words.len() / 2) as u8];
        let parts: [&[u8]; 16] = [
            // The type of a message, which is 0, and its length (section 2.1.2).
            &(length as u32).to_be_bytes(),
            b"\xffSMB",
            &[ask.command],
            &[0; 4],
            &[FLAGS],
            &flags.to_le_bytes(),
            &process[2..],
            &[0; 10],
            &self.share.to_le_bytes(),
            &process[..2],
            &self.user.to_le_bytes(),
            &[0; 2],
            &count,
            &ask.words,
            &size,
            &ask.data,
        ];
        let mut bytes = std::mem::take(&mut self.spare);
        bytes.clear();
        parts.iter().for_each(|part| bytes.extend_from_slice(part));
        self.talk.give(&bytes).map_err(sending)?;
        if !body.is_empty() {
            self.talk.give(body).map_err(sending)?;
        }
        self.asked += (bytes.len() + body.len()) as u64;
        self.spare = bytes;
        Ok(())
    }
    /// The answer to the message that went out last.
    fn hear(&mut self, command: u8) -> Result<Reply> {
        loop {
            self.fill(4)?;
            let head: [u8; 4] = self.talk.waiting()[..4].try_into().map_err(|_| WEIRD)?;
            self.talk.consume(4);
            let size = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
            match head[0] {
                0 if size <= usize::from(ROOM) + HEAD => {
                    self.fill(size)?;
                    let mut bytes = std::mem::take(&mut self.spare);
                    bytes.clear();
                    bytes.extend_from_slice(&self.talk.waiting()[..size]);
                    self.talk.consume(size);
                    return Reply::read(bytes, command).ok_or(WEIRD);
                }
                // Some servers look now and then whether the client is still there.
                0x85 if size == 0 => {}
                _ => return Err(WEIRD),
            }
        }
    }
    /// Wait for so many bytes.
    fn fill(&mut self, size: usize) -> Result<()> {
        while self.talk.waiting().len() < size {
            if self.talk.more().map_err(unheard)?.is_none() {
                return Err(LOST);
            }
        }
        Ok(())
    }
    /// Whether a text goes out in UTF-16.
    fn wide(&self, text: &[u8]) -> bool {
        self.able & UNICODE != 0 && foreign(text)
    }

    /// Agree on the dialect, and sign in.
    fn enter(&mut self, host: &[u8], login: Option<(Vec<u8>, Vec<u8>)>) -> Result<()> {
        // The original looks at this first too, but only once it is connected.
        let (name, password) = login.ok_or(DENIED)?;
        let mut ask = Ask::new(NEGOTIATE, false, &[]);
        ask.data = b"\x02NT LM 0.12\0".to_vec();
        let hello = self.ask(ask)?;
        const NONE: Error = (7, "Could not connect to server");
        if hello.fault.is_some() || hello.word(0)? != 0 {
            return Err(NONE);
        }
        // A server without challenges would get the password itself.
        let nonce = hello.data().get(..8).and_then(|b| b.try_into().ok());
        let safe = hello.number::<1>(2)?[0] & 2 != 0;
        let nonce = nonce.filter(|_| safe).ok_or(NONE)?;
        self.room = u32::from_le_bytes(hello.number(7)?) as usize;
        self.able = u32::from_le_bytes(hello.number(19)?);
        let mark = name.iter().position(|b| matches!(b, b'/' | b'\\'));
        let (domain, user) = match mark {
            Some(at) => (&name[..at], &name[at + 1..]),
            None => (host, &name[..]),
        };
        let password = &password[..];
        let login = Login {
            domain,
            user,
            password,
        };
        let (flags, info) = (0, Vec::new());
        let challenge = Challenge { flags, nonce, info };
        // The older of the two answers falls to anyone who hears it, and no server needs it
        // beside the other one.
        let proof = prove(&challenge, &login, [0; 8], 0).nt;
        let size = (proof.len() as u16).to_le_bytes();
        let mut ask = Ask::new(
            SETUP,
            self.wide(user) || self.wide(domain),
            &[
                &[0xff, 0, 0, 0],
                &ROOM.to_le_bytes(),
                &[1, 0, 1, 0],
                &hello.number::<4>(15)?,
                &size,
                &size,
                &[0; 4],
                &(LARGE_FILES | self.able & UNICODE).to_le_bytes(),
            ],
        );
        ask.data = [&proof[..], &proof].concat();
        let texts = [user, domain, std::env::consts::OS.as_bytes(), b"curl"];
        let ask = texts.into_iter().fold(ask, Ask::text);
        let reply = self.ask(ask)?;
        self.user = reply.mark(28);
        reply.fault.map_or(Ok(()), |_| Err(DENIED))
    }
    /// Open a file of a share. The result is its number, its size, and when it last changed.
    fn open(&mut self, name: &[u8], put: bool) -> Result<([u8; 2], u64, u64)> {
        let wide = self.wide(name);
        let units = String::from_utf8_lossy(name).encode_utf16().count();
        let size = if wide { 2 * units } else { name.len() };
        let size = u16::try_from(size).map_err(|_| MISSING)?;
        // To read, or to read and to write. A new file takes the place of an old one.
        let (access, how) = if put {
            (0xc000_0000_u32, 5_u32)
        } else {
            (0x8000_0000, 1)
        };
        let words: [&[u8]; 8] = [
            &[0xff, 0, 0, 0, 0],
            &size.to_le_bytes(),
            &[0; 8],
            &access.to_le_bytes(),
            &[0; 12],
            // Others can read it, write to it, and delete it meanwhile.
            &7_u32.to_le_bytes(),
            &how.to_le_bytes(),
            &[0; 9],
        ];
        let reply = self.ask(Ask::new(OPEN, wide, &words).text(name))?;
        match reply.fault {
            Some(Fault::Access) => return Err((9, "Access denied to remote resource")),
            Some(Fault::Other) => return Err(MISSING),
            None => {}
        }
        let (time, size) = (reply.number(27)?, reply.number(55)?);
        let number = reply.number(5)?;
        Ok((number, u64::from_le_bytes(size), u64::from_le_bytes(time)))
    }
    /// Ask for a part of a file, and for nothing behind its end. The result is its size.
    fn want(&mut self, file: [u8; 2], at: u64, left: u64) -> Result<u16> {
        let most = self.piece(LARGE_READ);
        let count = left.min(most as u64) as u16;
        let place = at.to_le_bytes();
        let words: [&[u8]; 7] = [
            &[0xff, 0, 0, 0],
            &file,
            &place[..4],
            &count.to_le_bytes(),
            &count.to_le_bytes(),
            &[0; 6],
            &place[4..],
        ];
        self.send(Ask::new(READ, false, &words), &[])?;
        Ok(count)
    }
    /// The message that has at most so many bytes of the file, and where they lie in it.
    fn part(&mut self, count: u16) -> Result<(Vec<u8>, Range<usize>)> {
        let reply = self.hear(READ)?;
        if reply.fault.is_some() {
            return Err(LOST);
        }
        let (size, start) = (usize::from(reply.word(10)?), usize::from(reply.word(12)?));
        let more = reply.word(14)?;
        let part = start..start + size;
        let lies = part.end <= reply.bytes.len() && (size == 0 || start > HEAD);
        match lies && more == 0 && size <= usize::from(count) {
            true => Ok((reply.bytes, part)),
            false => Err(WEIRD),
        }
    }
    /// Write a part of a file. The result is how much of it the server took.
    fn write(&mut self, file: [u8; 2], at: u64, bytes: &[u8]) -> Result<usize> {
        // The bytes come behind the words, their length, and one byte to an even place.
        const START: u16 = 64;
        let place = at.to_le_bytes();
        let words: [&[u8]; 7] = [
            &[0xff, 0, 0, 0],
            &file,
            &place[..4],
            &[0; 10],
            &(bytes.len() as u16).to_le_bytes(),
            &START.to_le_bytes(),
            &place[4..],
        ];
        let mut ask = Ask::new(WRITE, false, &words);
        ask.data = vec![0];
        self.send(ask, bytes)?;
        let reply = self.hear(WRITE)?;
        if reply.fault.is_some() {
            return Err(UNSENT);
        }
        let count = usize::from(reply.word(4)?);
        match count {
            0 => Err(UNSENT),
            _ if count > bytes.len() => Err(WEIRD),
            _ => Ok(count),
        }
    }
    /// How many bytes of a file fit into a message, which is more for a server that `can`.
    fn piece(&self, can: u32) -> usize {
        match self.able & can {
            0 => self.room.saturating_sub(100).clamp(512, PIECE),
            _ => PIECE,
        }
    }
    /// Close the file and leave the share. The result tells whether the file closed.
    fn leave(&mut self, file: Option<[u8; 2]>) -> Result<bool> {
        let mut closed = true;
        if let Some(file) = file {
            let reply = self.ask(Ask::new(CLOSE, false, &[&file, &[0; 4]]))?;
            closed = reply.fault.is_none();
        }
        self.ask(Ask::new(UNTREE, false, &[])).map(|_| closed)
    }
}
const MISSING: Error = (78, "Remote file not found");

/// The share and the file that a path names, which has a backslash between its parts.
fn place(url: &Url) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut path = clean(url.path())?;
    path.iter_mut()
        .filter(|b| **b == b'/')
        .for_each(|b| *b = b'\\');
    let path = path.strip_prefix(b"\\").unwrap_or(&path);
    if !path.contains(&b'\\') {
        return Err((3, "missing share in URL path for SMB"));
    }
    let (share, file) = split(path, b'\\');
    Ok((share.to_vec(), file.to_vec()))
}

pub(crate) fn smb(this: &mut Try, url: &Url, name: &'static str) -> Result<()> {
    let place = place(url)?;
    let login = this.login(url)?;
    let talk = Talk::open(this, url, name, name == "smbs")?;
    let mut session = Session {
        talk,
        user: 0,
        share: 0,
        able: 0,
        room: 0,
        asked: 0,
        spare: Vec::new(),
    };
    let entered = session.enter(&url.host, login);
    this.info.asked = session.asked;
    if let Err(error) = entered {
        return Err(session.talk.fail(this, error));
    }
    session.talk.begin(this);
    this.info.ready = this.info.start.elapsed();
    let result = transfer(this, &mut session, &url.host, place);
    this.info.asked = session.asked;
    match result {
        // The words for a server that knows the user are others than before.
        Err(error) if error != TIME => {
            session.talk.close(this);
            Err(error)
        }
        result => session.talk.end(this, result),
    }
}
fn transfer(
    this: &mut Try,
    session: &mut Session,
    host: &[u8],
    (share, file): (Vec<u8>, Vec<u8>),
) -> Result<()> {
    let body = this.body.filter(|_| this.put);
    let source = body.map(|body| Cursor::new(body.bytes.clone()));
    if source
        .as_ref()
        .is_some_and(|source| source.left().is_none())
    {
        return Err(failed(
            55,
            "SMB upload needs to know the size up front".into(),
        ));
    }
    let share = [b"\\\\", host, b"\\", &share].concat();
    let wide = session.wide(&share);
    let mut ask = Ask::new(TREE, wide, &[&[0xff, 0, 0, 0, 0, 0, 0, 0]]).text(&share);
    // The type of the share, which is any, is never in UTF-16.
    ask.data.extend(b"?????\0");
    let reply = session.ask(ask)?;
    if reply.fault.is_some() {
        return Err(MISSING);
    }
    session.share = reply.mark(24);
    let (number, size, time) = match session.open(&file, source.is_some()) {
        Ok(found) => found,
        Err(error) if error == MISSING || error.0 == 9 => {
            let _ = session.leave(None);
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    let done = match source {
        Some(source) => put(this, session, number, source),
        None => {
            // The times count tenths of microseconds since 1601.
            let seconds = |time: u64| i64::try_from(time / 10_000_000).ok();
            let time = seconds(time).filter(|_| time > 0);
            this.info.modified = time.map(|at| at - 11_644_473_600);
            get(this, session, number, size)
        }
    };
    let left = match done {
        // Nothing more goes over a connection that is broken or too slow.
        Err(error) if error.0 == TIME.0 || error == WEIRD => Ok(true),
        _ => session.leave(Some(number)),
    };
    done?;
    match left? || !this.put {
        true => Ok(()),
        // The server could not keep all that it took.
        false => Err(UNSENT),
    }
}

fn get(this: &mut Try, session: &mut Session, file: [u8; 2], size: u64) -> Result<()> {
    let opts = this.opts;
    if opts.has("head") {
        // The original has nothing to show either.
        return Err(WEIRD);
    }
    let mut at = match this.sink.how {
        How::Resume(offset) => offset,
        _ => 0,
    };
    let left = size.checked_sub(at).ok_or(BEYOND)?;
    meter::expect(Some(left));
    this.info.expected = Some(left);
    this.sink.begins();
    let written = Cell::new(0);
    let counted = Counted::new(&mut *this.sink, opts, &written);
    let mut out = Paced::new(counted, opts.size("limit-rate"), this.deadline)
        .since(this.info.start)
        .whole();
    // An empty file is read too, as a folder can look like one.
    let mut asked = session.want(file, at, left);
    let result = loop {
        let (message, part) = match asked.and_then(|count| session.part(count)) {
            Ok(part) => part,
            Err(error) => break Err(error),
        };
        let bytes = &message[part];
        if bytes.is_empty() && at < size {
            let left = size - at;
            break Err(failed(
                18,
                format!("end of response with {left} bytes missing"),
            ));
        }
        if this.info.first.is_zero() {
            this.info.first = this.info.start.elapsed();
        }
        if !bytes.is_empty() {
            trace::got(bytes);
            meter::got(bytes.len());
        }
        at += bytes.len() as u64;
        // The server gets the next part ready while this one goes out.
        asked = match at < size {
            true => session.want(file, at, size - at),
            false => Ok(0),
        };
        if let Err(error) = out.write_all(bytes) {
            this.info.size = written.get();
            if at < size && asked.is_ok() {
                let _ = session.hear(READ);
            }
            return Err(told(this, error));
        }
        session.spare = message;
        if at >= size {
            break Ok(());
        }
    };
    this.info.size = written.get();
    result
}

fn put(this: &mut Try, session: &mut Session, file: [u8; 2], mut source: Cursor) -> Result<()> {
    meter::upload(source.left());
    let rate = this.opts.size("limit-rate");
    let mut paced = Paced::new(io::sink(), rate, this.deadline).since(this.info.start);
    let most = session.piece(LARGE_WRITE);
    while !source.over() {
        let at = source.at();
        let bytes = source.next(most).map_err(sending)?;
        let bytes = &bytes[..bytes.len().min(most)];
        paced.write_all(bytes).map_err(sending)?;
        let count = session.write(file, at, bytes)?;
        source.consume(count);
        meter::sent(count);
        this.info.uploaded += count as u64;
    }
    Ok(())
}

#[test]
fn places() {
    let read = |text: &str| {
        let url = Url::parse_typed(format!("ftp://h{text}").as_bytes()).unwrap();
        place(&url).ok()
    };
    let pair = |share: &str, file: &str| Some((share.into(), file.into()));
    assert_eq!(read("/a/b%20c/d"), pair("a", "b c\\d"));
    assert_eq!(read("/a%5Cb?c"), pair("a", "b"));
    assert_eq!(read("/a/"), pair("a", ""));
    for wrong in ["/", "/a", "/a/b%0Ac", "/a/b%00"] {
        assert_eq!(read(wrong), None, "{wrong}");
    }
}
#[test]
fn texts() {
    // The words of a message end at an odd place, so UTF-16 needs a byte before it.
    let ask = Ask::new(OPEN, true, &[&[0; 48]]).text("ä".as_bytes());
    assert_eq!(ask.data, [0, 0xe4, 0, 0, 0]);
    let ask = Ask::new(OPEN, false, &[&[0; 48]]).text("ä".as_bytes());
    assert_eq!(ask.data, [0xc3, 0xa4, 0]);
}
#[test]
fn faults() {
    let read = |text: [u8; 4], nt| Fault::read(text, nt);
    assert_eq!(read([0; 4], false), None);
    assert_eq!(read([1, 0, 5, 0], false), Some(Fault::Access));
    assert_eq!(read([1, 0, 2, 0], false), Some(Fault::Other));
    assert_eq!(read([0x22, 0, 0, 0xc0], true), Some(Fault::Access));
    assert_eq!(read([0x34, 0, 0, 0xc0], true), Some(Fault::Other));
    // More data than fit are no error.
    assert_eq!(read([5, 0, 0, 0x80], true), None);
}
