//! rtmp:// and rtmps://, after the specifications of RTMP 1.0 and AMF 0 that Adobe
//! published. The output is an FLV file, and so is what -T sends. The sections named here are
//! those of the first one.
use super::{
    body::{Cursor, PIECE},
    console, meter,
    talk::{clean, failed, told, unheard, Talk, WEIRD},
    trace,
    transfer::{sending, Counted, Try, TIME},
    Error, Result,
};
use bu_http::{
    url::{split, Url},
    Paced,
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    io::{self, Write},
    time::{Duration, Instant},
};

/// The types of messages (sections 5.4 and 7.1).
const SIZE: u8 = 1;
const ABORT: u8 = 2;
const HEARD: u8 = 3;
const CONTROL: u8 = 4;
const WINDOW: u8 = 5;
const LIMIT: u8 = 6;
const AUDIO: u8 = 8;
const VIDEO: u8 = 9;
const DATA: u8 = 18;
const COMMAND: u8 = 20;
const MANY: u8 = 22;
/// The events of a CONTROL message (section 7.1.7).
const OVER: u16 = 1;
const LENGTH: u16 = 3;
const PING: u16 = 6;
const PONG: u16 = 7;

/// The most of a message in one chunk, until a side says another number, and what an upload
/// says.
const FIRST: usize = 128;
const LARGE: usize = 4096;
/// The most bytes of messages whose end has not come.
const MOST: usize = 64 << 20;
/// How many bytes this side takes before it says that they came, as in the original.
const PATIENCE: u32 = 5_000_000;
/// How long a server can take to say that an upload is over.
const SOON: Duration = Duration::from_secs(1);

const HANDSHAKE: usize = 1536;
/// The start of an FLV file with audio and video, and the length of the tag before the first.
const FLV: &[u8; 13] = b"FLV\x01\x05\0\0\0\x09\0\0\0\0";
/// The length of the start of a tag.
const TAG: usize = 11;

const REFUSED: Error = (2, "Failed initialization");
const LOST: Error = (
    18,
    "The server ended the connection before the end of the stream",
);
const CUT: Error = (26, "The FLV file for the upload ends within a tag");
const ALIEN: Error = (26, "The upload is not an FLV file");

struct Message {
    kind: u8,
    time: u32,
    body: Vec<u8>,
}
/// What the last header of a chunk stream said, and the message that is on its way there.
#[derive(Default)]
struct Part {
    kind: u8,
    size: usize,
    time: u32,
    step: u32,
    long: bool,
    body: Vec<u8>,
}
type Parts = BTreeMap<u32, Part>;

fn number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |all, b| all << 8 | u32::from(*b))
}
/// Read one chunk (section 5.3.1), with at most `size` bytes of a message. The result is how
/// long it is and the message that it ends, or None if more has to come.
fn chunk(bytes: &[u8], parts: &mut Parts, size: usize) -> Result<Option<(usize, Option<Message>)>> {
    let mut at = 0;
    let mut take = |count: usize| {
        let some = bytes.get(at..at + count);
        at += count;
        some
    };
    let Some(first) = take(1).map(|b| b[0]) else {
        return Ok(None);
    };
    let id = match first & 63 {
        0 => take(1).map(|b| 64 + u32::from(b[0])),
        1 => take(2).map(|b| 64 + u32::from(b[0]) + (u32::from(b[1]) << 8)),
        own => Some(own.into()),
    };
    let form = first >> 6;
    let head = take([11, 7, 3, 0][usize::from(form)]);
    let (Some(id), Some(head)) = (id, head) else {
        return Ok(None);
    };
    let known = parts.get(&id);
    let have = known.map_or(0, |part| part.body.len());
    let inside = have > 0;
    if known.is_none() && form > 0 || inside && form < 3 {
        return Err(WEIRD);
    }
    // The bytes that are there stay where they are until the chunk is whole.
    let mut part = known.map_or_else(Part::default, |part| Part {
        body: Vec::new(),
        ..*part
    });
    if head.len() >= 7 {
        part.size = number(&head[3..6]) as usize;
        part.kind = head[6];
    }
    if form < 3 {
        part.step = number(&head[..3]);
        part.long = part.step == 0x00ff_ffff;
    }
    if part.long {
        match take(4).map(number) {
            Some(step) => part.step = step,
            None => return Ok(None),
        }
    }
    let Some(piece) = take(size.min(part.size - have)) else {
        return Ok(None);
    };
    if !inside {
        part.time = match form {
            0 => part.step,
            _ => part.time.wrapping_add(part.step),
        };
    }
    if let Some(known) = parts.get_mut(&id) {
        part.body = std::mem::take(&mut known.body);
    }
    part.body.extend(piece);
    let whole = part.body.len() == part.size;
    let message = whole.then(|| Message {
        kind: part.kind,
        time: part.time,
        body: std::mem::take(&mut part.body),
    });
    parts.insert(id, part);
    let held: usize = parts.values().map(|part| part.body.len()).sum();
    if held > MOST {
        return Err(WEIRD);
    }
    Ok(Some((at, message)))
}
/// A message in chunks. Each one has a header of its own, so none depends on another.
fn chunks(id: u8, stream: [u8; 4], message: &Message, size: usize) -> Vec<u8> {
    let Message { kind, time, body } = message;
    let (short, long) = match time {
        0..0x00ff_ffff => (*time, None),
        _ => (0x00ff_ffff, Some(time.to_be_bytes())),
    };
    let mut out = vec![id];
    out.extend(&short.to_be_bytes()[1..]);
    out.extend(&(body.len() as u32).to_be_bytes()[1..]);
    out.push(*kind);
    out.extend(stream);
    out.extend(long.into_iter().flatten());
    for (place, piece) in body.chunks(size).enumerate() {
        if place > 0 {
            out.push(0xc0 | id);
            out.extend(long.into_iter().flatten());
        }
        out.extend(piece);
    }
    out
}

/// A value of AMF 0, as far as it matters here.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Number(f64),
    Truth(bool),
    Text(Vec<u8>),
    Object(Vec<(Vec<u8>, Value)>),
    Null,
    Other,
}
impl Value {
    /// Read the values of a message, up to the first that makes no sense.
    fn list(mut bytes: &[u8]) -> Vec<Self> {
        let mut out = Vec::new();
        while let Some(value) = Self::read(&mut bytes, 0).filter(|_| out.len() < 64) {
            out.push(value);
        }
        out
    }
    fn read(from: &mut &[u8], depth: usize) -> Option<Self> {
        const DEEP: usize = 16;
        if depth > DEEP {
            return None;
        }
        Some(match cut(from, 1)?[0] {
            0 => Self::Number(f64::from_be_bytes(cut(from, 8)?.try_into().ok()?)),
            1 => Self::Truth(cut(from, 1)?[0] != 0),
            2 => Self::Text(word(from, 2)?),
            3 => Self::object(from, depth)?,
            5 | 6 | 13 => Self::Null,
            7 => cut(from, 2).map(|_| Self::Other)?,
            8 => cut(from, 4).and_then(|_| Self::object(from, depth))?,
            10 => {
                for _ in 0..number(cut(from, 4)?) {
                    Self::read(from, depth + 1)?;
                }
                Self::Other
            }
            11 => cut(from, 10).map(|_| Self::Other)?,
            12 | 15 => Self::Text(word(from, 4)?),
            16 => word(from, 2).and_then(|_| Self::object(from, depth))?,
            _ => return None,
        })
    }
    fn object(from: &mut &[u8], depth: usize) -> Option<Self> {
        let mut all = Vec::new();
        loop {
            let name = word(from, 2)?;
            if name.is_empty() && from.first() == Some(&9) {
                cut(from, 1)?;
                return Some(Self::Object(all));
            }
            all.push((name, Self::read(from, depth + 1)?));
        }
    }
    fn write(&self, out: &mut Vec<u8>) {
        let name = |out: &mut Vec<u8>, text: &[u8]| {
            out.extend((text.len() as u16).to_be_bytes());
            out.extend(text);
        };
        match self {
            Self::Number(value) => out.extend([&[0], &value.to_be_bytes()[..]].concat()),
            Self::Truth(value) => out.extend([1, u8::from(*value)]),
            Self::Text(text) => {
                out.push(2);
                name(out, text);
            }
            Self::Object(all) => {
                out.push(3);
                for (key, value) in all {
                    name(out, key);
                    value.write(out);
                }
                out.extend([0, 0, 9]);
            }
            Self::Null | Self::Other => out.push(5),
        }
    }
    fn text(text: &[u8]) -> Self {
        Self::Text(text.to_vec())
    }
    /// A text of an object.
    fn get(&self, key: &str) -> Option<&[u8]> {
        let Self::Object(all) = self else {
            return None;
        };
        all.iter().find_map(|(name, value)| match value {
            Self::Text(text) if name == key.as_bytes() => Some(&text[..]),
            _ => None,
        })
    }
}
fn cut<'a>(from: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (some, rest) = from.split_at_checked(count)?;
    *from = rest;
    Some(some)
}
/// A text with its length in this many bytes in front.
fn word(from: &mut &[u8], size: usize) -> Option<Vec<u8>> {
    let size = number(cut(from, size)?) as usize;
    cut(from, size).map(<[u8]>::to_vec)
}
fn write(values: &[Value]) -> Vec<u8> {
    let mut out = Vec::new();
    values.iter().for_each(|value| value.write(&mut out));
    out
}

/// What the parts of a URL are to a server.
#[derive(Debug, PartialEq)]
struct Place {
    /// The application, as it is in the URL, and the stream in it.
    app: Vec<u8>,
    name: Vec<u8>,
}
impl Place {
    /// The original takes up to three parts of the path for the application, but always leaves
    /// the last one to the stream, and it knows one name that has a single part. It counts the
    /// slashes after a question mark too, as an application can have a query of its own.
    fn read(target: &[u8]) -> Result<Self> {
        const SINGLE: &[u8] = b"ondemand";
        let path = target.strip_prefix(b"/").unwrap_or(target);
        let slashes = path.iter().enumerate().filter(|(_, b)| **b == b'/');
        let mut ends = slashes.map(|(at, _)| at).take(3);
        let end = match split(path, b'/').0 {
            SINGLE => ends.next(),
            _ => ends.last(),
        };
        let (app, name) = match end {
            Some(end) => (&path[..end], &path[end + 1..]),
            None => (path, &b""[..]),
        };
        let mark = name.iter().position(|b| *b == b'?');
        let (name, query) = name.split_at(mark.unwrap_or(name.len()));
        // The end of a file name says how a server stores it, which goes to the front.
        let kinds: [(&[u8], &[u8]); 4] = [
            (b".mp4", b"mp4:"),
            (b".f4v", b"mp4:"),
            (b".mp3", b"mp3:"),
            (b".flv", b""),
        ];
        let kind = |(end, start)| Some((name.strip_suffix(end)?, start));
        let name = match kinds.into_iter().find_map(kind) {
            Some((_, start)) if !start.is_empty() && name.starts_with(start) => name.to_vec(),
            Some((bare, start)) => [start, bare].concat(),
            None => name.to_vec(),
        };
        let query = if query.len() > 1 { query } else { b"" };
        let name = clean(&[&name, query].concat())?;
        let app = app.to_vec();
        clean(&app)?;
        if name.len().max(app.len()) > usize::from(u16::MAX) / 2 {
            return Err((3, "Too long name of a stream"));
        }
        Ok(Self { app, name })
    }
}

struct Session {
    talk: Talk,
    parts: Parts,
    /// The size of the chunks of the server, and of ours.
    size: usize,
    own: usize,
    /// The bytes that came, how many of them the server knows of, and how many it lets go by.
    came: u64,
    known: u64,
    window: u32,
    /// The number of the last command.
    count: f64,
    stream: [u8; 4],
    /// The server said that the stream is over.
    over: bool,
}
impl Session {
    fn give(&mut self, bytes: &[u8]) -> Result<()> {
        self.talk.give(bytes).map_err(sending)
    }
    fn send(&mut self, id: u8, stream: [u8; 4], kind: u8, body: Vec<u8>) -> Result<()> {
        let time = 0;
        let bytes = chunks(id, stream, &Message { kind, time, body }, self.own);
        self.give(&bytes)
    }
    /// Send a message about the connection.
    fn control(&mut self, kind: u8, parts: &[&[u8]]) -> Result<()> {
        self.send(2, [0; 4], kind, parts.concat())
    }
    /// Send a command, and give its number.
    fn command(&mut self, name: &str, own: bool, more: &[Value]) -> Result<f64> {
        self.count += 1.0;
        let head = [Value::text(name.as_bytes()), Value::Number(self.count)];
        let (id, stream) = if own { (8, self.stream) } else { (3, [0; 4]) };
        self.send(id, stream, COMMAND, write(&[&head, more].concat()))?;
        Ok(self.count)
    }
    fn greet(&mut self) -> Result<()> {
        let mut hello = [0; 1 + HANDSHAKE];
        hello[0] = 3;
        // The time and four zeros come before the random bytes (section 5.2.3).
        bu_sys::random_bytes(&mut hello[9..]).map_err(|_| super::BAD)?;
        self.give(&hello)?;
        while self.talk.waiting().len() < 1 + 2 * HANDSHAKE {
            if self.talk.waiting().first().is_some_and(|b| *b != 3) {
                return Err(gone("This is no server of RTMP"));
            }
            self.more()?;
        }
        let answer = self.talk.waiting()[1..=HANDSHAKE].to_vec();
        self.talk.consume(1 + 2 * HANDSHAKE);
        self.give(&answer)
    }
    fn more(&mut self) -> Result<()> {
        match self.talk.more().map_err(unheard)? {
            Some(_) => Ok(()),
            None => Err(LOST),
        }
    }
    /// The next message that is not about the connection, if it is there. With `wait`, it is.
    fn next(&mut self, wait: bool) -> Result<Option<Message>> {
        loop {
            if let Some((count, message)) = chunk(self.talk.waiting(), &mut self.parts, self.size)?
            {
                self.talk.consume(count);
                self.came += count as u64;
                // The server waits when it knows of too few.
                if self.came - self.known > u64::from(self.window / 2) {
                    self.known = self.came;
                    let count = (self.came as u32).to_be_bytes();
                    self.control(HEARD, &[&count])?;
                }
                let Some(message) = message else {
                    continue;
                };
                if !self.manage(&message)? {
                    return Ok(Some(message));
                }
                if self.over {
                    return Ok(None);
                }
                continue;
            }
            if wait {
                self.more()?;
                continue;
            }
            match self.talk.there() {
                Ok(Some(_)) => {}
                Ok(None) => return Err(LOST),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(unheard(e)),
            }
        }
    }
    /// Do what a message about the connection says. The result is false for another one.
    fn manage(&mut self, message: &Message) -> Result<bool> {
        let body = &message.body[..];
        let value = body.get(..4).map(number);
        match (message.kind, value) {
            (SIZE, Some(size)) => {
                self.size = (size & 0x7fff_ffff).max(1) as usize;
            }
            (ABORT, Some(id)) => {
                if let Some(part) = self.parts.get_mut(&id) {
                    part.body.clear();
                }
            }
            (WINDOW, Some(window)) => self.window = window.max(2),
            (LIMIT, Some(_)) => self.control(WINDOW, &[&PATIENCE.to_be_bytes()])?,
            (CONTROL, _) => match (body.get(..2).map(number), body.get(2..6)) {
                (Some(event), Some(time)) if event == PING.into() => {
                    self.control(CONTROL, &[&PONG.to_be_bytes(), time])?;
                }
                (Some(event), Some(stream)) if event == OVER.into() => {
                    // The number of a stream has its low byte first only in a header.
                    let own = u32::from_le_bytes(self.stream);
                    self.over |= own != 0 && number(stream) == own;
                }
                _ => {}
            },
            (HEARD, _) => {}
            (SIZE | ABORT | WINDOW | LIMIT, None) => return Err(WEIRD),
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// Wait for the answer to a command.
    fn answer(&mut self, number: f64) -> Result<Vec<Value>> {
        loop {
            let Some(message) = self.next(true).map_err(early)? else {
                return Err(REFUSED);
            };
            let values = values(&message).unwrap_or_default();
            let ours = values.get(1) == Some(&Value::Number(number));
            match values.first() {
                Some(Value::Text(name)) if ours && name == b"_result" => return Ok(values),
                Some(Value::Text(name)) if ours && name == b"_error" => {
                    return Err(refuse(&values));
                }
                Some(Value::Text(name)) if name == b"close" => return Err(refuse(&values)),
                _ => {
                    if let Said::Refused = said(&values) {
                        return Err(refuse(&values));
                    }
                }
            }
        }
    }
    /// Agree on the application, and get a stream.
    fn enter(&mut self, this: &mut Try, url: &Url, name: &str, place: &Place) -> Result<()> {
        self.greet().map_err(early)?;
        let port = match url.authority.ends_with(b"]") || !url.authority.contains(&b':') {
            true => format!(":{}", url.port),
            false => String::new(),
        };
        // The login of a URL stays out of it.
        let host = url.authority.rsplit(|b| *b == b'@').next();
        let host = host.unwrap_or_default();
        let base = [
            name.as_bytes(),
            b"://",
            host,
            port.as_bytes(),
            b"/",
            &place.app,
        ];
        let base = base.concat();
        let field = |name: &str, value| (name.as_bytes().to_vec(), value);
        let app = field("app", Value::text(&place.app));
        let base = field("tcUrl", Value::Text(base));
        let about = match this.put {
            true => vec![app, field("type", Value::text(b"nonprivate")), base],
            // What this side can play, which is anything (section 7.2.1.1).
            false => vec![
                app,
                base,
                field("fpad", Value::Truth(false)),
                field("capabilities", Value::Number(15.0)),
                field("audioCodecs", Value::Number(3191.0)),
                field("videoCodecs", Value::Number(252.0)),
                field("videoFunction", Value::Number(1.0)),
            ],
        };
        let number = self.command("connect", false, &[Value::Object(about)])?;
        self.answer(number)?;
        if this.put {
            let size = (LARGE as u32).to_be_bytes();
            self.control(SIZE, &[&size])?;
            self.own = LARGE;
            // Some servers want these from a publisher.
            for name in ["releaseStream", "FCPublish"] {
                self.command(name, false, &[Value::Null, Value::text(&place.name)])?;
            }
        }
        let number = self.command("createStream", false, &[Value::Null])?;
        let answer = self.answer(number)?;
        let Some(Value::Number(stream)) = answer.get(3) else {
            return Err(WEIRD);
        };
        self.stream = (*stream as u32).to_le_bytes();
        Ok(())
    }
    /// End the stream, as the server need not find out by itself.
    fn leave(&mut self) -> Result<()> {
        let stream = f64::from(u32::from_le_bytes(self.stream));
        let more = [Value::Null, Value::Number(stream)];
        self.command("deleteStream", false, &more).map(drop)
    }
}
/// The connection ended, or the server made no sense, before there was a stream.
fn early(error: Error) -> Error {
    match error == LOST {
        true => gone("The server ended the connection. It may not know the application."),
        false => error,
    }
}
fn gone(text: &str) -> Error {
    console::say(format!("ERROR: {text}\n").as_bytes());
    REFUSED
}
/// The values of a command, or of data for a player.
fn values(message: &Message) -> Option<Vec<Value>> {
    match message.kind {
        COMMAND | DATA => Some(Value::list(&message.body)),
        // The same with a byte in front, from a server that knows AMF 3 too.
        15 | 17 => message.body.get(1..).map(Value::list),
        _ => None,
    }
}

/// What a server says about a stream (section 7.2.2).
enum Said {
    /// It begins.
    Begins,
    Over,
    Refused,
    Other,
}
fn code(values: &[Value]) -> Option<(&[u8], &[u8])> {
    let all = values
        .iter()
        .filter_map(|v| Some((v.get("code")?, v.get("level"))));
    let (code, level) = all.last()?;
    Some((code, level.unwrap_or_default()))
}
fn said(values: &[Value]) -> Said {
    let known = matches!(values.first(), Some(Value::Text(name)) if name == b"onStatus" || name == b"onPlayStatus");
    match code(values).filter(|_| known) {
        Some((_, b"error")) => Said::Refused,
        Some((b"NetStream.Play.Start" | b"NetStream.Publish.Start", _)) => Said::Begins,
        Some((
            b"NetStream.Play.Stop"
            | b"NetStream.Play.Complete"
            | b"NetStream.Play.UnpublishNotify"
            | b"NetStream.Unpublish.Success",
            _,
        )) => Said::Over,
        Some((
            b"NetStream.Failed"
            | b"NetStream.Play.Failed"
            | b"NetStream.Play.StreamNotFound"
            | b"NetConnection.Connect.InvalidApp",
            _,
        )) => Said::Refused,
        _ => Said::Other,
    }
}
fn refuse(values: &[Value]) -> Error {
    let code = code(values).map_or(&b"refused"[..], |(code, _)| code);
    gone(&format!("Closing connection: {}", code.escape_ascii()))
}

/// The tags of an FLV file for a message with media.
fn tags(message: &Message, out: &mut Vec<u8>) {
    let Message { kind, time, body } = message;
    let mut tag = |kind: u8, time: u32, body: &[u8]| {
        let time = time.to_be_bytes();
        out.push(kind);
        out.extend(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend(&time[1..]);
        out.extend([time[0], 0, 0, 0]);
        out.extend(body);
        out.extend(((TAG + body.len()) as u32).to_be_bytes());
    };
    match *kind {
        AUDIO | VIDEO if !body.is_empty() => tag(*kind, *time, body),
        // The rest of the data is for a player.
        DATA if body.starts_with(META) => tag(DATA, *time, body),
        MANY => {
            // Tags as in a file, whose times count from that of the message (section 7.1.6).
            let mut rest = &body[..];
            let mut first = None;
            while let Some((head, body)) = pick(&mut rest) {
                let (own, at) = (head[0], number(&[head[7], head[4], head[5], head[6]]));
                let first = *first.get_or_insert(at);
                if matches!(own, AUDIO | VIDEO | DATA) {
                    tag(own, time.wrapping_add(at.wrapping_sub(first)), body);
                }
            }
        }
        _ => {}
    }
}
const META: &[u8] = b"\x02\0\x0aonMetaData";
/// The next tag of a file: its start, and its body.
fn pick<'a>(from: &mut &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
    let size = number(from.get(1..4)?) as usize;
    let tag = from.get(..TAG + size + 4)?;
    *from = &from[tag.len()..];
    Some((&tag[..TAG], &tag[TAG..TAG + size]))
}

pub(crate) fn rtmp(this: &mut Try, url: &Url, name: &'static str) -> Result<()> {
    let place = Place::read(&url.target)?;
    let talk = Talk::open(this, url, name, name == "rtmps")?;
    let mut session = Session {
        talk,
        parts: Parts::new(),
        size: FIRST,
        own: FIRST,
        came: 0,
        known: 0,
        window: PATIENCE,
        count: 0.0,
        stream: [0; 4],
        over: false,
    };
    let entered = session.enter(this, url, name, &place);
    if entered.is_ok() {
        session.talk.begin(this);
        this.info.ready = this.info.start.elapsed();
    }
    let result = entered.and_then(|()| match this.body.filter(|_| this.put) {
        Some(body) => put(
            this,
            &mut session,
            &place.name,
            Cursor::new(body.bytes.clone()),
        ),
        None => get(this, &mut session, &place.name),
    });
    match result {
        Err(error) if error != TIME => {
            session.talk.close(this);
            Err(error)
        }
        result => session.talk.end(this, result),
    }
}

fn get(this: &mut Try, session: &mut Session, name: &[u8]) -> Result<()> {
    let opts = this.opts;
    // Without a start, a server plays a live stream, or else a stored one (section 7.2.2.1).
    session.command("play", true, &[Value::Null, Value::text(name)])?;
    // Enough time for a whole film, or the server sends it no faster than a player shows it.
    let stream = u32::from_le_bytes(session.stream).to_be_bytes();
    let time = 7_200_000_u32.to_be_bytes();
    session.control(CONTROL, &[&LENGTH.to_be_bytes(), &stream, &time])?;
    this.sink.begins();
    let written = Cell::new(0);
    let mut out = Counted::new(&mut *this.sink, opts, &written);
    // The wait comes behind a tag, so that no end of the time leaves a part of one.
    let mut paced =
        Paced::new(io::sink(), opts.size("limit-rate"), this.deadline).since(this.info.start);
    let mut begun = false;
    let mut text = Vec::new();
    let result = loop {
        let message = match session.next(true) {
            Ok(Some(message)) => message,
            Ok(None) => break Ok(()),
            Err(error) if !begun => break Err(early(error)),
            Err(error) => break Err(error),
        };
        if let Some(values) = values(&message) {
            match said(&values) {
                Said::Over => break Ok(()),
                Said::Refused if begun => {
                    break Err(failed(LOST.0, "The server ended the stream".into()))
                }
                Said::Refused => break Err(refuse(&values)),
                // As in the original, there is nothing to show.
                Said::Begins if opts.has("head") => break Ok(()),
                _ => {}
            }
        }
        text.clear();
        tags(&message, &mut text);
        if text.is_empty() {
            continue;
        }
        if !begun {
            text.splice(..0, *FLV);
            begun = true;
            this.info.first = this.info.start.elapsed();
        }
        trace::got(&text);
        // One message can have many tags, and each of them has a time of its own.
        let mut rest = &text[if text.starts_with(FLV) { FLV.len() } else { 0 }..];
        let mut at = 0;
        while at < text.len() {
            if pick(&mut rest).is_none() {
                rest = &[];
            }
            let tag = &text[at..text.len() - rest.len()];
            at += tag.len();
            meter::got(tag.len());
            if let Err(error) = out.write_all(tag).and_then(|()| paced.write_all(tag)) {
                this.info.size = written.get();
                return Err(told(this, error));
            }
        }
    };
    this.info.size = written.get();
    result?;
    // Nothing more is wanted, so it does not matter whether the server is still there.
    let _ = session.leave();
    Ok(())
}

fn put(this: &mut Try, session: &mut Session, name: &[u8], mut source: Cursor) -> Result<()> {
    let live = [Value::Null, Value::text(name), Value::text(b"live")];
    session.command("publish", true, &live)?;
    loop {
        let message = session.next(true).map_err(early)?;
        let values = message.as_ref().and_then(values).unwrap_or_default();
        match said(&values) {
            Said::Begins => break,
            Said::Refused | Said::Over => return Err(refuse(&values)),
            Said::Other => {}
        }
    }
    meter::upload(source.left());
    let rate = this.opts.size("limit-rate");
    let mut paced = Paced::new(io::sink(), rate, this.deadline).since(this.info.start);
    // Several parts for each second, so that the server sees the rate too.
    let most = rate.map_or(PIECE, |rate| (rate / 8).clamp(256, PIECE as u64) as usize);
    let mut file = Vec::new();
    let mut started = false;
    loop {
        attend(session, &source)?;
        let piece = source.next(most).map_err(sending)?;
        let count = piece.len().min(most);
        if count == 0 {
            break;
        }
        let piece = &piece[..count];
        paced.write_all(piece).map_err(sending)?;
        file.extend(piece);
        trace::sent(piece);
        source.consume(count);
        meter::sent(count);
        let mut rest = &file[..];
        if !started && rest.len() >= FLV.len() {
            // The start names its own length, and the first tag has none before it.
            let skip = number(&rest[5..9]) as usize + 4;
            if !rest.starts_with(b"FLV") || skip < FLV.len() {
                return Err(failed(ALIEN.0, ALIEN.1.into()));
            }
            if rest.len() < skip {
                continue;
            }
            rest = &rest[skip..];
            started = true;
        }
        if started {
            let mut bytes = Vec::new();
            while let Some((head, body)) = pick(&mut rest) {
                tag(head, body, session.stream, &mut bytes);
            }
            session.give(&bytes)?;
        }
        file = rest.to_vec();
        this.info.uploaded += count as u64;
    }
    let count = source.at();
    trace::info(&format!("upload completely sent off: {count} bytes"));
    let more = [Value::Null, Value::text(name)];
    session.command("FCUnpublish", false, &more)?;
    session.leave()?;
    finish(session)?;
    match started {
        true if file.is_empty() => Ok(()),
        true => Err(failed(CUT.0, CUT.1.into())),
        false => Err(failed(ALIEN.0, ALIEN.1.into())),
    }
}
/// Make the message for a tag of a file.
fn tag(head: &[u8], body: &[u8], stream: [u8; 4], out: &mut Vec<u8>) {
    let kind = head[0] & 0x1f;
    if !matches!(kind, AUDIO | VIDEO | DATA) {
        return;
    }
    let body = match kind == DATA && body.starts_with(META) {
        // This keeps the facts for those who come later.
        true => [&write(&[Value::text(b"@setDataFrame")]), body].concat(),
        false => body.to_vec(),
    };
    let time = number(&[head[7], head[4], head[5], head[6]]);
    let message = Message { kind, time, body };
    out.extend(chunks(4, stream, &message, LARGE));
}
/// Hear what the server says while an upload waits for more of its source.
fn attend(session: &mut Session, source: &Cursor) -> Result<()> {
    loop {
        while let Some(message) = session.next(false).map_err(stopped)? {
            let values = values(&message).unwrap_or_default();
            if let Said::Refused | Said::Over = said(&values) {
                return Err(refuse(&values));
            }
        }
        let Some(flow) = source.awaits().filter(|flow| !flow.ready()) else {
            return Ok(());
        };
        let seen = session.talk.connection.stand(false, Some(flow.fd()));
        seen.map_err(sending)?;
    }
}
fn stopped(error: Error) -> Error {
    match error == LOST {
        true => failed(
            55,
            "The server ended the connection during the upload".into(),
        ),
        false => error,
    }
}
/// Wait until the server has it all. One that did not take the stream ends the connection with
/// an error, as it never read all that went out.
fn finish(session: &mut Session) -> Result<()> {
    let end = session.talk.connection.until(None);
    let soon = Instant::now() + SOON;
    let soon = end.map_or(soon, |end| end.min(soon));
    session.talk.connection.until(Some(soon));
    let result = loop {
        match session.next(true) {
            Ok(Some(message)) => {
                let values = values(&message).unwrap_or_default();
                match said(&values) {
                    Said::Over => break Ok(()),
                    Said::Refused => break Err(refuse(&values)),
                    _ => {}
                }
            }
            Ok(None) => break Ok(()),
            // Not every server says something.
            Err(error) if error == LOST || error.0 == TIME.0 => break Ok(()),
            Err(_) => break Err(stopped(LOST)),
        }
    };
    session.talk.connection.until(end);
    result
}

#[test]
fn places() {
    let read = |text: &str| {
        let place = Place::read(text.as_bytes()).unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (text(place.app), text(place.name))
    };
    // Each of these is what the original sends.
    for (target, app, name) in [
        ("/vod/a.flv", "vod", "a"),
        ("/vod/a.flv?x=1&y=2", "vod", "a?x=1&y=2"),
        ("/vod/a.mp4", "vod", "mp4:a"),
        ("/vod/a.f4v?t", "vod", "mp4:a?t"),
        ("/vod/a.mp3", "vod", "mp3:a"),
        ("/vod/mp4:x.mp4", "vod", "mp4:x.mp4"),
        ("/vod/mp4:a.flv", "vod", "mp4:a"),
        ("/vod/mp3:x.mp3", "vod", "mp3:x.mp3"),
        ("/vod/x.FLV", "vod", "x.FLV"),
        ("/vod/x.flv%3Fa=1", "vod", "x.flv?a=1"),
        ("/vod//a.flv", "vod/", "a"),
        ("/vod/inst/a", "vod/inst", "a"),
        ("/vod/x/y/z/a.flv", "vod/x/y", "z/a"),
        ("/vod?t=1/x.mp4", "vod?t=1", "mp4:x"),
        ("/vod/a?t=b/c", "vod/a?t=b", "c"),
        ("/vod/a?t=b%2Fc", "vod", "a?t=b/c"),
        ("/ondemand/x/y.mp4", "ondemand", "mp4:x/y"),
        ("/vod", "vod", ""),
        ("/", "", ""),
    ] {
        assert_eq!(read(target), (app.into(), name.into()), "{target}");
    }
    assert!(Place::read(b"/vod/a%0Ab").is_err());
}
#[test]
fn messages_in_chunks() {
    let sent = |time, size: usize| Message {
        kind: VIDEO,
        time,
        body: (0..size).map(|n| n as u8).collect(),
    };
    let mut parts = Parts::new();
    // Every part of a chunk but the last wants more, and changes nothing.
    for (time, size) in [(5, 300), (0x0123_4567, 300), (0x00ff_ffff, 1), (9, 0)] {
        let all = chunks(4, [1, 0, 0, 0], &sent(time, size), FIRST);
        let (mut rest, mut got) = (&all[..], None);
        while !rest.is_empty() {
            let whole = (0..=rest.len()).find_map(|end| {
                let found = chunk(&rest[..end], &mut parts, FIRST).unwrap()?;
                assert_eq!(found.0, end);
                Some(found)
            });
            let (count, message) = whole.unwrap();
            rest = &rest[count..];
            got = message;
        }
        let got = got.unwrap();
        assert_eq!((got.time, got.body), (time, sent(time, size).body));
    }
    // The shorter headers count from the one before (section 5.3.1.2).
    let mut take = |bytes: &[u8]| {
        let (count, message) = chunk(bytes, &mut parts, FIRST).unwrap().unwrap();
        assert_eq!(count, bytes.len());
        message.map(|m| (m.kind, m.time, m.body))
    };
    take(b"\x05\0\0\x64\0\0\x02\x08\x01\0\0\0ab").unwrap();
    let next = take(b"\x45\0\0\x0a\0\0\x01\x09c");
    assert_eq!(next, Some((VIDEO, 110, b"c".to_vec())));
    assert_eq!(take(b"\x85\0\0\x05d"), Some((VIDEO, 115, b"d".to_vec())));
    assert_eq!(take(b"\xc5e"), Some((VIDEO, 120, b"e".to_vec())));
    // Longer numbers of chunk streams, and one that nobody began.
    take(b"\x00\x06\0\0\0\0\0\x01\x08\x01\0\0\0a").unwrap();
    assert_eq!(take(b"\xc1\x06\0b"), Some((AUDIO, 0, b"b".to_vec())));
    assert!(chunk(b"\xc9a", &mut parts, FIRST).is_err());
}
#[test]
fn media() {
    let of = |kind, time, body: &[u8]| Message {
        kind,
        time,
        body: body.to_vec(),
    };
    let made = |message: &Message| {
        let mut out = Vec::new();
        tags(message, &mut out);
        out
    };
    let one = made(&of(AUDIO, 0x0102_0304, b"xy"));
    assert_eq!(one, b"\x08\0\0\x02\x02\x03\x04\x01\0\0\0xy\0\0\0\x0d");
    assert!(made(&of(DATA, 0, b"\x02\0\x02on")).is_empty());
    // The times in there count from the first one.
    let inside = [made(&of(AUDIO, 70, b"a")), made(&of(VIDEO, 75, b"b"))].concat();
    let want = [made(&of(AUDIO, 1000, b"a")), made(&of(VIDEO, 1005, b"b"))].concat();
    assert_eq!(made(&of(MANY, 1000, &inside)), want);
}
#[test]
fn values_come_back() {
    let object = Value::Object(vec![
        (b"code".to_vec(), Value::text(b"NetStream.Play.Stop")),
        (b"level".to_vec(), Value::text(b"status")),
        (b"n".to_vec(), Value::Truth(true)),
    ]);
    let all = [
        Value::text(b"onStatus"),
        Value::Number(1.5),
        Value::Null,
        object,
    ];
    let bytes = write(&all);
    assert_eq!(Value::list(&bytes), all);
    assert!(matches!(said(&all), Said::Over));
    // An array of nothing but arrays, and one with more than there is.
    assert!(Value::list(&b"\x0a\0\0\0\x01".repeat(100_000)).is_empty());
    assert!(Value::list(b"\x0a\xff\xff\xff\xff\x05").is_empty());
}
