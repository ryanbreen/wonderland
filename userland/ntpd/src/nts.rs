//! Network Time Security (RFC 8915): what a client and a server say to agree on keys, the cookies
//! in which a server hands its state to the clients, and the fields that protect a packet.
//! Nothing here opens a connection; `ke` does.
use crate::packet::HEADER;
use bu_cipher::siv::{Siv, TAG};
use bu_tls::Exporter;
use std::{collections::VecDeque, io, path::PathBuf};

/// The protocol over TLS (section 4), and its port.
pub(super) const PROTOCOL: &[u8] = b"ntske/1";
pub(super) const PORT: u16 = 4460;
/// The most bytes that one side takes from the other.
pub(super) const MOST: usize = 1 << 16;
/// The cookies that a client holds.
pub(super) const COOKIES: usize = 8;

/// The ciphers of RFC 5297, by their numbers in IANA's list. A key has 32 bytes, 48, or 64.
pub(super) const AEADS: [(&str, u16); 3] =
    [("AES_SIV_CMAC_256", 15), ("AES_SIV_CMAC_384", 16), ("AES_SIV_CMAC_512", 17)];
fn key_size(aead: u16) -> usize {
    (usize::from(aead) - 13) * 16
}

/// The kinds of the records of section 4.1.
mod kind {
    pub const END: u16 = 0;
    pub const NEXT: u16 = 1;
    pub const ERROR: u16 = 2;
    pub const WARNING: u16 = 3;
    pub const AEAD: u16 = 4;
    pub const COOKIE: u16 = 5;
    pub const SERVER: u16 = 6;
    pub const PORT: u16 = 7;
    pub const CRITICAL: u16 = 1 << 15;
}
/// The kinds of the fields after the header of a packet (sections 5.3 to 5.6).
mod field {
    pub const UNIQUE: u16 = 0x0104;
    pub const COOKIE: u16 = 0x0204;
    pub const PLACEHOLDER: u16 = 0x0304;
    pub const SEAL: u16 = 0x0404;
}

fn number(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}
/// The critical bit and the kind, the size, and the body.
fn record(out: &mut Vec<u8>, kind: u16, body: &[u8]) {
    out.extend(kind.to_be_bytes());
    out.extend((body.len() as u16).to_be_bytes());
    out.extend(body);
}
/// The records before the end, or nothing yet.
fn records(mut bytes: &[u8]) -> Option<Vec<(u16, &[u8])>> {
    let mut found = Vec::new();
    loop {
        let (head, rest) = bytes.split_first_chunk::<4>()?;
        let (kind, size) = (number(head), number(&head[2..]).into());
        let body = rest.get(..size)?;
        if kind & !kind::CRITICAL == kind::END {
            return Some(found);
        }
        found.push((kind, body));
        bytes = &rest[size..];
    }
}
/// Whether a whole message is here.
pub(super) fn is_whole(bytes: &[u8]) -> bool {
    records(bytes).is_some()
}

/// The keys of both directions, which one connection gives to its two ends.
#[derive(Clone, PartialEq)]
pub(super) struct Keys {
    pub aead: u16,
    /// From the client to the server, and back.
    pub there: Vec<u8>,
    pub back: Vec<u8>,
}
impl Keys {
    /// Section 5.1.
    pub fn draw(exporter: &Exporter, aead: u16) -> Self {
        let key = |way| {
            let [high, low] = aead.to_be_bytes();
            let context = [0, 0, high, low, way];
            exporter.key("EXPORTER-network-time-security", &context, key_size(aead))
        };
        Self { aead, there: key(0), back: key(1) }
    }
}
impl Drop for Keys {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.there);
        bu_sys::wipe(&mut self.back);
    }
}

/// What a client asks a server for keys.
pub(super) fn question(aead: u16) -> Vec<u8> {
    let mut out = Vec::new();
    record(&mut out, kind::CRITICAL | kind::NEXT, &[0, 0]);
    record(&mut out, kind::AEAD, &aead.to_be_bytes());
    record(&mut out, kind::CRITICAL | kind::END, &[]);
    out
}
/// What the server says to that.
#[derive(Debug, PartialEq)]
pub(super) struct Deal {
    pub aead: u16,
    pub cookies: Vec<Vec<u8>>,
    /// The time server, where it is not the server that gave the keys.
    pub server: Option<Vec<u8>>,
    pub port: Option<u16>,
}
impl Deal {
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let bad = |what: &str| format!("the answer {what}");
        let records = records(bytes).ok_or_else(|| bad("is not complete"))?;
        let (mut next, mut aead, mut port) = (None, None, None);
        let (mut cookies, mut server) = (Vec::new(), None);
        for (code, body) in records {
            let pair = (body.len() == 2).then(|| number(body));
            let once = |old: &Option<u16>| match (old, pair) {
                (None, Some(new)) => Ok(Some(new)),
                _ => Err(bad("has a record of the wrong size, or has one twice")),
            };
            match code & !kind::CRITICAL {
                kind::ERROR => {
                    let why = match pair {
                        Some(0) => "it does not know a record of the request",
                        Some(1) => "the request is bad",
                        Some(2) => "it has an internal error",
                        _ => "it gives no known reason",
                    };
                    return Err(format!("the server refuses: {why}"));
                }
                kind::WARNING => return Err(bad("has a warning that is not known")),
                kind::NEXT => next = once(&next)?,
                kind::AEAD if body.is_empty() => {
                    return Err("the server has none of the ciphers that were asked for".into());
                }
                kind::AEAD => aead = once(&aead)?,
                // A packet has to have room for as many as are missing.
                kind::COOKIE if body.is_empty() || body.len() > 1024 => {
                    return Err(bad("has a cookie of a size that no packet can take"));
                }
                kind::COOKIE => {
                    if cookies.len() < COOKIES {
                        cookies.push(body.to_vec());
                    }
                }
                kind::SERVER => {
                    let good = |b: &u8| b.is_ascii_alphanumeric() || b".:-_".contains(b);
                    if server.is_some() || body.is_empty() || !body.iter().all(good) {
                        return Err(bad("names no good time server"));
                    }
                    server = Some(body.to_vec());
                }
                kind::PORT => port = once(&port)?,
                other if code & kind::CRITICAL != 0 => {
                    return Err(bad(&format!("needs a record of the unknown kind {other}")));
                }
                _ => {}
            }
        }
        if next != Some(0) {
            return Err("the server does not speak NTP version 4".into());
        }
        let known = |aead: &u16| AEADS.iter().any(|(_, id)| id == aead);
        let aead = aead.filter(known).ok_or_else(|| bad("names no known cipher"))?;
        if cookies.is_empty() || port == Some(0) {
            return Err(bad("has no cookie, or no good port"));
        }
        Ok(Self { aead, cookies, server, port })
    }
}

/// Which cipher the server takes for a request, or the code of the error and what a log says.
/// `usual` is for a client that asks for none that there is.
pub(super) fn wanted(bytes: &[u8], usual: u16) -> Result<u16, (u16, String)> {
    let bad = |why: &str| (1, why.to_owned());
    let records = records(bytes).ok_or_else(|| bad("the request is not complete"))?;
    let (mut next, mut aead) = (None, None);
    for (code, body) in records {
        let list = || {
            let sound = !body.is_empty() && body.len() % 2 == 0;
            sound.then(|| body.chunks_exact(2).map(number).collect::<Vec<_>>())
        };
        match code & !kind::CRITICAL {
            kind::NEXT if next.is_none() => next = list(),
            kind::AEAD if aead.is_none() => aead = list(),
            kind::NEXT | kind::AEAD => return Err(bad("a record comes twice")),
            // These are for the other side alone.
            kind::ERROR | kind::WARNING | kind::COOKIE => {
                return Err(bad("a record is not one of a client"));
            }
            kind::SERVER | kind::PORT => {}
            other if code & kind::CRITICAL != 0 => {
                return Err((0, format!("a record of the unknown kind {other}")));
            }
            _ => {}
        }
    }
    if !next.is_some_and(|all| all.contains(&0)) {
        return Err(bad("the client does not ask for NTP version 4"));
    }
    let aeads = aead.ok_or_else(|| bad("the client names no cipher"))?;
    let known = |aead: &u16| AEADS.iter().any(|(_, id)| id == aead);
    Ok(aeads.into_iter().find(known).unwrap_or(usual))
}
/// The answer to it, with new cookies.
pub(super) fn answer(aead: u16, cookies: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    record(&mut out, kind::CRITICAL | kind::NEXT, &[0, 0]);
    record(&mut out, kind::AEAD, &aead.to_be_bytes());
    cookies.iter().for_each(|cookie| record(&mut out, kind::COOKIE, cookie));
    record(&mut out, kind::CRITICAL | kind::END, &[]);
    out
}
pub(super) fn refusal(code: u16) -> Vec<u8> {
    let mut out = Vec::new();
    record(&mut out, kind::CRITICAL | kind::ERROR, &code.to_be_bytes());
    record(&mut out, kind::CRITICAL | kind::END, &[]);
    out
}

/// The kind of a field, where it begins, and its body.
type Field<'a> = (u16, usize, &'a [u8]);
/// The fields of a packet from `at` on. Their sizes are of whole words.
fn fields(bytes: &[u8], mut at: usize) -> Option<Vec<Field<'_>>> {
    let mut found = Vec::new();
    while at < bytes.len() {
        let head = bytes.get(at..at + 4)?;
        let size = usize::from(number(&head[2..]));
        if size < 4 || size % 4 != 0 {
            return None;
        }
        found.push((number(head), at, bytes.get(at + 4..at + size)?));
        at += size;
    }
    Some(found)
}
fn field(out: &mut Vec<u8>, kind: u16, body: &[u8]) {
    let size = body.len().next_multiple_of(4);
    out.extend(kind.to_be_bytes());
    out.extend((size as u16 + 4).to_be_bytes());
    out.extend(body);
    out.resize(out.len() + size - body.len(), 0);
}
/// Add the field that vouches for all before it and hides `inside`.
fn seal(out: &mut Vec<u8>, key: &[u8], inside: &[u8]) -> io::Result<()> {
    let nonce = bu_cipher::random::<16>()?;
    let hidden = Siv::new(key).seal(&[out, &nonce], inside);
    let mut body = Vec::new();
    body.extend((nonce.len() as u16).to_be_bytes());
    body.extend((hidden.len() as u16).to_be_bytes());
    body.extend(nonce);
    body.extend(hidden);
    field(out, field::SEAL, &body);
    Ok(())
}
/// What that field, which begins at `at`, hides, if it vouches for the rest.
fn unseal(bytes: &[u8], at: usize, body: &[u8], key: &[u8]) -> Option<Vec<u8>> {
    let (head, rest) = body.split_first_chunk::<4>()?;
    let (nonce, hidden) = (usize::from(number(head)), usize::from(number(&head[2..])));
    let text = rest.get(nonce.next_multiple_of(4)..)?.get(..hidden)?;
    // Whoever uses a shorter number leaves as much room as the answer needs.
    let room = nonce.next_multiple_of(4).max(16) + hidden.next_multiple_of(4);
    if nonce == 0 || hidden < TAG || rest.len() < room {
        return None;
    }
    Siv::new(key).open(&[&bytes[..at], &rest[..nonce]], text)
}
/// Whether what follows the header is a list of fields, and not the code of a key, whose number
/// is below 65536.
pub(super) fn is_extended(bytes: &[u8]) -> bool {
    bytes.get(HEADER..HEADER + 2).is_some_and(|kind| number(kind) != 0)
}

/// What a client and a server have agreed on, on the client's side.
pub(super) struct Session {
    keys: Keys,
    /// Each is for one request. The newest are at the end.
    pub cookies: VecDeque<Vec<u8>>,
    /// The number of the last request.
    unique: [u8; 32],
    /// The server did not know a cookie, and nothing good has come since. The
    /// number is of the request that it refused.
    pub refused: Option<u64>,
}
impl Session {
    pub fn new(keys: Keys, cookies: Vec<Vec<u8>>) -> Self {
        Self { keys, cookies: cookies.into(), unique: [0; 32], refused: None }
    }
    /// Protect a request, for which it takes a cookie. The answer has as many as are missing
    /// then, up to what a packet can take. False when there is none left.
    pub fn protect(&mut self, bytes: &mut Vec<u8>) -> io::Result<bool> {
        self.unique = bu_cipher::random()?;
        let Some(cookie) = self.cookies.pop_front() else { return Ok(false) };
        field(bytes, field::UNIQUE, &self.unique);
        let missing = COOKIES - 1 - self.cookies.len().min(COOKIES - 1);
        let room = (1200usize.saturating_sub(bytes.len() + 40) / (cookie.len() + 7)).max(1) - 1;
        field(bytes, field::COOKIE, &cookie);
        for _ in 0..missing.min(room) {
            field(bytes, field::PLACEHOLDER, &vec![0; cookie.len()]);
        }
        seal(bytes, &self.keys.there, &[])?;
        Ok(true)
    }
    /// The cookies of an answer that is one to the last request and that the keys vouch for.
    pub fn check(&self, bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
        let fields = fields(bytes, HEADER)?;
        let end = fields.iter().position(|(kind, ..)| *kind == field::SEAL)?;
        if !self.is_ours(&fields[..end]) {
            return None;
        }
        let (_, at, body) = fields[end];
        let inside = unseal(bytes, at, body, &self.keys.back)?;
        let inside = self::fields(&inside, 0)?;
        let cookies = inside.iter().filter(|(kind, ..)| *kind == field::COOKIE);
        Some(cookies.map(|(.., body)| body.to_vec()).filter(|b| !b.is_empty()).collect())
    }
    /// Whether an answer that nothing vouches for is at least one to the last request.
    pub fn is_answer(&self, bytes: &[u8]) -> bool {
        fields(bytes, HEADER).is_some_and(|fields| self.is_ours(&fields))
    }
    fn is_ours(&self, fields: &[Field<'_>]) -> bool {
        let mut own = fields.iter().filter(|(kind, ..)| *kind == field::UNIQUE);
        own.next().is_some_and(|(.., body)| *body == self.unique) && own.next().is_none()
    }
    /// Keep the cookies of a good answer.
    pub fn take(&mut self, cookies: Vec<Vec<u8>>) {
        self.refused = None;
        self.cookies.extend(cookies);
        self.cookies.truncate(COOKIES);
    }
}

/// How many cookies were made and read, by the age of their key.
#[derive(Clone, Copy, Default)]
pub(super) struct Cookies {
    pub made: u64,
    pub read: u64,
    /// By the present key, the one before it, the one before that, and older ones.
    pub ages: [u64; 4],
    /// By a key that is gone.
    pub old: u64,
    pub bad: u64,
}

const DAY: i64 = 86400;
/// The present key and those of the days before it.
const DAYS: usize = 10;

/// The keys that hide what a cookie holds. Each serves for a day, and opens what it made for some
/// days more. The file has the time of the newest one, the size of all of them, and each with its
/// number, the newest first.
pub(super) struct Jar {
    path: PathBuf,
    /// When the newest was made, in seconds since 1970.
    since: i64,
    size: usize,
    keys: VecDeque<(u32, Vec<u8>)>,
    pub counts: Cookies,
}
impl Drop for Jar {
    fn drop(&mut self) {
        self.keys.iter_mut().for_each(|(_, key)| bu_sys::wipe(key));
    }
}
impl Jar {
    /// Read the file, or begin one. The text says what was wrong with it.
    pub fn open(path: PathBuf, now: i64) -> io::Result<(Self, Option<&'static str>)> {
        let mut jar =
            Self { path, since: now, size: 32, keys: VecDeque::new(), counts: Cookies::default() };
        let mut note = None;
        match read_secret(&jar.path) {
            Ok(mut text) => {
                match parse(&text) {
                    Some((since, size, keys)) => {
                        (jar.since, jar.size, jar.keys) = (since, size, keys);
                    }
                    None => note = Some("is not one of cookie keys, and is replaced"),
                }
                bu_sys::wipe(&mut text);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        jar.renew(now, false)?;
        Ok((jar, note))
    }
    /// Once a day a new key is used, and the oldest one goes. The new one counts only when the
    /// file has it, so that a restart does not lose it. Before the clock is right, which `sure`
    /// says, only a jar without any key gets one.
    pub fn renew(&mut self, now: i64, sure: bool) -> io::Result<()> {
        let passed = now.saturating_sub(self.since);
        if !self.keys.is_empty() && (!sure || (0..DAY).contains(&passed)) {
            return Ok(());
        }
        let mut new = vec![0; self.size];
        let id = u32::from_be_bytes(bu_cipher::random()?);
        if bu_sys::random_bytes(&mut new)? != new.len() {
            return Err(io::Error::other("short random read"));
        }
        let gone = usize::try_from(passed / DAY).unwrap_or(0).max(1) - 1;
        let kept = self.keys.len().min(DAYS.saturating_sub(gone + 1));
        let mut text = format!("T: {now}\nL: {}\n", self.size);
        let own = self.keys.iter().take(kept).map(|(id, key)| (*id, key));
        for (id, key) in std::iter::once((id, &new)).chain(own) {
            text += &format!("I: {id}\nK: {}\n", bu_mac::hex(key));
        }
        let mut text = text.into_bytes();
        let done = write_secret(&self.path, &text);
        bu_sys::wipe(&mut text);
        if done.is_err() {
            bu_sys::wipe(&mut new);
            return done;
        }
        self.keys.iter_mut().skip(kept).for_each(|(_, key)| bu_sys::wipe(key));
        self.keys.truncate(kept);
        self.keys.push_front((id, new));
        self.since = now;
        Ok(())
    }
    /// A cookie: the number of the key, one that is used once, and both keys of the client,
    /// hidden (section 6).
    pub fn make(&mut self, keys: &Keys) -> io::Result<Vec<u8>> {
        let (id, key) = &self.keys[0];
        let mut out = id.to_le_bytes().to_vec();
        out.extend(bu_cipher::random::<16>()?);
        let mut text = u32::from(keys.aead).to_le_bytes().to_vec();
        text.extend(&keys.there);
        text.extend(&keys.back);
        let hidden = Siv::new(key).seal(&[&out, &out[4..]], &text);
        bu_sys::wipe(&mut text);
        out.extend(hidden);
        self.counts.made += 1;
        Ok(out)
    }
    pub fn read(&mut self, cookie: &[u8]) -> Option<Keys> {
        self.counts.read += 1;
        let Some((head, hidden)) = cookie.split_first_chunk::<20>() else {
            self.counts.bad += 1;
            return None;
        };
        let id = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let Some(age) = self.keys.iter().position(|(own, _)| *own == id) else {
            self.counts.old += 1;
            return None;
        };
        let text = Siv::new(&self.keys[age].1).open(&[head, &head[4..]], hidden);
        let keys = text.and_then(|mut text| {
            let (aead, rest) = text.split_first_chunk::<4>()?;
            let aead = u16::try_from(u32::from_le_bytes(*aead)).ok()?;
            let known = AEADS.iter().any(|(_, id)| *id == aead);
            let keys = (known && rest.len() == 2 * key_size(aead)).then(|| {
                let (there, back) = rest.split_at(key_size(aead));
                Keys { aead, there: there.to_vec(), back: back.to_vec() }
            });
            bu_sys::wipe(&mut text);
            keys
        });
        match keys {
            Some(_) => self.counts.ages[age.min(3)] += 1,
            None => self.counts.bad += 1,
        }
        keys
    }
}
/// The time, the size, and the keys of a file.
type Kept = (i64, usize, VecDeque<(u32, Vec<u8>)>);
fn parse(text: &[u8]) -> Option<Kept> {
    let text = std::str::from_utf8(text).ok()?;
    let lines: Vec<_> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    let value = |line: &'_ str, name| line.strip_prefix(name).map(|v| v.trim().to_owned());
    let (head, rest) = lines.split_first_chunk::<2>()?;
    let since = value(head[0], "T:")?.parse().ok()?;
    let size = value(head[1], "L:")?.parse().ok().filter(|size| matches!(size, 32 | 48 | 64))?;
    let pairs = rest.chunks(2).take(DAYS).map(|pair| {
        let id = value(pair[0], "I:")?.parse().ok()?;
        let mut key = value(pair.get(1)?, "K:")?.into_bytes();
        let bytes = crate::keys::unhex(&key).filter(|key| key.len() == size);
        bu_sys::wipe(&mut key);
        Some((id, bytes?))
    });
    let keys = pairs.collect::<Option<VecDeque<_>>>()?;
    (!keys.is_empty()).then_some((since, size, keys))
}
fn read_secret(path: &std::path::Path) -> io::Result<Vec<u8>> {
    use io::Read;
    let mut text = Vec::with_capacity(4096);
    std::fs::File::open(path)?.take(4096).read_to_end(&mut text)?;
    Ok(text)
}
/// Only the owner can read it, and nobody ever sees a part of it.
fn write_secret(path: &std::path::Path, text: &[u8]) -> io::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut beside = path.as_os_str().to_owned();
    beside.push(".new");
    let beside = PathBuf::from(beside);
    let _ = std::fs::remove_file(&beside);
    let mut how = std::fs::OpenOptions::new();
    let file = how.write(true).create_new(true).mode(0o600).open(&beside);
    let done = file.and_then(|mut file| {
        file.write_all(text)?;
        file.sync_all()?;
        std::fs::rename(&beside, path)
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    done
}

/// A request that a cookie vouches for, and what its answer needs.
pub(super) struct Request {
    keys: Keys,
    unique: Vec<u8>,
    /// One, and as many more as the client left room for.
    cookies: usize,
}
/// What the fields of a request come to.
pub(super) enum Reading {
    /// The client is who the cookie was given to.
    Good(Request),
    /// It has a cookie or a seal that is not good. The number is for the answer.
    Bad(Vec<u8>),
    /// It asks for no protection, or makes no sense.
    Other,
}
pub(super) fn read(bytes: &[u8], jar: &mut Jar) -> Reading {
    let Some(fields) = fields(bytes, HEADER) else { return Reading::Other };
    let Some(end) = fields.iter().position(|(kind, ..)| *kind == field::SEAL) else {
        return Reading::Other;
    };
    let (_, at, body) = fields[end];
    let one = |wanted: u16| {
        let mut all = fields[..end].iter().filter(|(kind, ..)| *kind == wanted);
        all.next().filter(|_| all.next().is_none()).map(|(.., body)| *body)
    };
    let (Some(unique), Some(cookie)) = (one(field::UNIQUE), one(field::COOKIE)) else {
        return Reading::Other;
    };
    if unique.len() < 16 {
        return Reading::Other;
    }
    let unique = unique.to_vec();
    let Some(keys) = jar.read(cookie) else { return Reading::Bad(unique) };
    if unseal(bytes, at, body, &keys.there).is_none() {
        return Reading::Bad(unique);
    }
    // Room for a cookie of another size would make the answer longer than the request.
    let room = |(kind, _, body): &&Field<'_>| {
        *kind == field::PLACEHOLDER && body.len() == cookie.len()
    };
    let more = fields[..end].iter().filter(room).count();
    Reading::Good(Request { keys, unique, cookies: 1 + more.min(COOKIES - 1) })
}
impl Request {
    /// The cookies for the client. They are made before the time of the
    /// answer is taken.
    pub fn fill(&self, jar: &mut Jar) -> io::Result<Vec<u8>> {
        let mut inside = Vec::new();
        for _ in 0..self.cookies {
            field(&mut inside, field::COOKIE, &jar.make(&self.keys)?);
        }
        Ok(inside)
    }
    /// Add the fields of the answer to its header.
    pub fn answer(&self, bytes: &mut Vec<u8>, inside: &[u8]) -> io::Result<()> {
        field(bytes, field::UNIQUE, &self.unique);
        seal(bytes, &self.keys.back, inside)
    }
}
/// The answer to a cookie that is not good has the client's number and nothing else.
pub(super) fn refuse(bytes: &mut Vec<u8>, unique: &[u8]) {
    field(bytes, field::UNIQUE, unique);
}

/// What the packets came to: the sent ones, the good ones, and the bad ones, as a client and as a
/// server.
#[derive(Clone, Copy, Default)]
pub(super) struct Counts {
    pub client: [u64; 3],
    pub server: [u64; 3],
    /// Requests for a protected answer that came where nobody gives one.
    pub strange: u64,
    /// Those who got keys here, those with whom TLS did not come about, and the others: how many,
    /// the seconds that they took, and those that this program worked for them.
    pub given: [(u64, f64, f64); 3],
    /// The keys that this host got, and could not get.
    pub got: [u64; 2],
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Folder;

    fn keys(aead: u16) -> Keys {
        let key = |byte| (byte..).take(key_size(aead)).collect();
        Keys { aead, there: key(1), back: key(100) }
    }
    fn jar(folder: &Folder) -> Jar {
        Jar::open(folder.0.join("keys"), 1000).unwrap().0
    }
    fn cookies(jar: &mut Jar, keys: &Keys, count: usize) -> Vec<Vec<u8>> {
        (0..count).map(|_| jar.make(keys).unwrap()).collect()
    }

    #[test]
    fn a_question_and_its_answer() {
        let asked = question(16);
        assert_eq!(asked, [0x80, 1, 0, 2, 0, 0, 0, 4, 0, 2, 0, 16, 0x80, 0, 0, 0]);
        assert_eq!(wanted(&asked, 15), Ok(16));
        let given = vec![vec![7; 104]; 3];
        let good = answer(16, &given);
        let deal = Deal::read(&good).unwrap();
        assert_eq!(deal, Deal { aead: 16, cookies: given, server: None, port: None });
        assert!(!is_whole(&good[..good.len() - 1]));
        assert!(Deal::read(&refusal(1)).unwrap_err().contains("bad"));
        // The records before the end: another server, a warning, and unknown ones.
        let with = |kind, body: &[u8]| {
            let mut out = Vec::new();
            record(&mut out, kind, body);
            out.extend(&good);
            Deal::read(&out)
        };
        let other = with(kind::SERVER, b"time.example").unwrap();
        assert_eq!(other.server.as_deref(), Some(&b"time.example"[..]));
        assert_eq!(with(kind::PORT, &[4, 0]).unwrap().port, Some(1024));
        assert!(with(99, b"x").is_ok());
        for (kind, body) in [
            (kind::CRITICAL | 99, &b"x"[..]),
            (kind::WARNING, &[0, 0]),
            (kind::SERVER, b"a b"),
            (kind::PORT, &[0, 0]),
            (kind::NEXT, &[0, 0]),
            (kind::AEAD, &[]),
        ] {
            assert!(with(kind, body).is_err(), "{kind}");
        }
        assert!(Deal::read(&answer(30, &[vec![7; 104]])).is_err());
        assert!(Deal::read(&answer(15, &[])).is_err());
    }

    #[test]
    fn a_server_follows_the_rules_for_requests() {
        let ask = |records: &[(u16, &[u8])]| {
            let mut out = Vec::new();
            records.iter().for_each(|(kind, body)| record(&mut out, *kind, body));
            record(&mut out, kind::CRITICAL, &[]);
            wanted(&out, 15).map_err(|(code, _)| code)
        };
        let next = (kind::CRITICAL | kind::NEXT, &[0u8, 0][..]);
        let aead = (kind::AEAD, &[0u8, 30, 0, 17][..]);
        assert_eq!(ask(&[next, aead, (99, b"")]), Ok(17));
        assert_eq!(ask(&[next, (kind::AEAD, &[0, 30])]), Ok(15));
        assert_eq!(ask(&[next, aead, (kind::CRITICAL | 99, b"")]), Err(0));
        let wrong: [&[(u16, &[u8])]; 6] = [
            &[next],
            &[aead],
            &[next, aead, aead],
            &[(kind::NEXT, &[0, 7]), aead],
            &[next, (kind::AEAD, &[15])],
            &[next, aead, (kind::COOKIE, b"x")],
        ];
        for records in wrong {
            assert_eq!(ask(records), Err(1), "{records:?}");
        }
    }

    #[test]
    fn a_packet_there_and_back() {
        let folder = Folder::new("nts-packet", &[]);
        let mut jar = jar(&folder);
        for (_, aead) in AEADS {
            let keys = keys(aead);
            let mut session = Session::new(keys.clone(), cookies(&mut jar, &keys, 5));
            let mut asked = vec![0x23; HEADER];
            assert!(session.protect(&mut asked).unwrap() && is_extended(&asked));
            assert_eq!(session.cookies.len(), 4);
            let Reading::Good(request) = read(&asked, &mut jar) else { panic!() };
            let inside = request.fill(&mut jar).unwrap();
            let mut answer = vec![0x24; HEADER];
            request.answer(&mut answer, &inside).unwrap();
            // Nobody can use this host to send another more than it got.
            assert_eq!(answer.len(), asked.len());
            let new = session.check(&answer).unwrap();
            session.take(new);
            assert_eq!(session.cookies.len(), COOKIES);
            assert!(session.cookies.iter().all(|c| jar.read(c).is_some_and(|k| k == keys)));
            // Each byte counts, both ways.
            for at in 0..asked.len() {
                asked[at] ^= 1;
                assert!(!matches!(read(&asked, &mut jar), Reading::Good(_)), "{at}");
                asked[at] ^= 1;
                answer[at] ^= 1;
                assert!(session.check(&answer).is_none(), "{at}");
                answer[at] ^= 1;
            }
            // An answer to the last request is none to this one.
            session.protect(&mut vec![0x23; HEADER]).unwrap();
            assert!(session.check(&answer).is_none() && !session.is_answer(&answer));
        }
    }

    #[test]
    fn a_refusal_has_the_number_of_the_request() {
        let folder = Folder::new("nts-refusal", &[]);
        let mut jar = jar(&folder);
        let mut session = Session::new(keys(15), vec![vec![9; 104]]);
        let mut asked = vec![0x23; HEADER];
        session.protect(&mut asked).unwrap();
        let Reading::Bad(unique) = read(&asked, &mut jar) else { panic!() };
        let mut answer = vec![0; HEADER];
        refuse(&mut answer, &unique);
        assert!(session.is_answer(&answer) && session.check(&answer).is_none());
        assert!(!session.protect(&mut vec![0x23; HEADER]).unwrap(), "no cookie is left");
    }

    #[test]
    fn cookies_of_the_last_days_are_good() {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new("nts-jar", &[("bad", "T: 5\nL: 32\nI: 1\nK: 00\n")]);
        let path = folder.0.join("keys");
        let mut own = jar(&folder);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let first = own.make(&keys(15)).unwrap();
        // Not before the clock is right, and only once a day.
        own.renew(1000 + DAY, false).unwrap();
        own.renew(1000 + DAY - 1, true).unwrap();
        assert_eq!(own.keys.len(), 1);
        for day in 1..10 {
            own.renew(1000 + day * DAY, true).unwrap();
            // A restart changes nothing.
            own = Jar::open(path.clone(), 0).unwrap().0;
            assert_eq!((own.keys.len() as i64, own.since), (day + 1, 1000 + day * DAY));
            assert!(own.read(&first).is_some_and(|k| k == keys(15)), "{day}");
        }
        own.renew(1000 + 10 * DAY, true).unwrap();
        assert!(own.read(&first).is_none());
        assert_eq!((own.counts.old, own.counts.ages), (1, [0, 0, 0, 1]));
        // The keys of a host that was off for days are as old as they are.
        own.renew(1000 + 15 * DAY, true).unwrap();
        assert_eq!(own.keys.len(), 6);
        // A file that cannot be written leaves the old key.
        let before = own.keys[0].0;
        own.path = folder.0.join("none/keys");
        assert!(own.renew(1000 + 16 * DAY, true).is_err());
        assert_eq!((own.keys[0].0, own.keys.len()), (before, 6));
        let (own, note) = Jar::open(folder.0.join("bad"), 7).unwrap();
        assert!(note.is_some() && own.keys.len() == 1);
    }

    #[test]
    fn damaged_messages_packets_and_files() {
        let folder = Folder::new("nts-damage", &[]);
        let mut jar = jar(&folder);
        let given = cookies(&mut jar, &keys(15), 8);
        let talk = [question(15), answer(15, &given), refusal(2)];
        bu_damage::run("nts-ke", 40_000, 1 << 20, &talk, |bytes| {
            let _ = (Deal::read(bytes), wanted(bytes, 15), is_whole(bytes));
        });
        let mut session = Session::new(keys(15), given[..3].to_vec());
        let mut packet = vec![0x23; HEADER];
        session.protect(&mut packet).unwrap();
        bu_damage::run("nts packets", 20_000, 1 << 20, &[packet], |bytes| {
            let _ = (is_extended(bytes), session.check(bytes), session.is_answer(bytes));
            if let Reading::Good(request) = read(bytes, &mut jar) {
                let inside = request.fill(&mut jar).unwrap();
                let mut answer = vec![0; HEADER];
                request.answer(&mut answer, &inside).unwrap();
                assert!(answer.len() <= bytes.len());
            }
        });
        let file = std::fs::read(folder.0.join("keys")).unwrap();
        bu_damage::run("nts keys", 20_000, 1 << 20, &[file], |bytes| drop(parse(bytes)));
        bu_damage::run("nts cookies", 20_000, 1 << 20, &given, |bytes| drop(jar.read(bytes)));
    }
}
