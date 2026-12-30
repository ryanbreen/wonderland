//! ASCII armor (RFC 9580, 6 and 7): blocks of packets in base64 with text around them, and texts
//! that are signed as they stand.
//!
//! What a file has is told apart here, once and for all: a block gives packets, and only the lines
//! behind a header of a signed text give a [`Clear`]. So no packet can pass for a signed text.
use crate::{
    algorithm::Hash,
    say::{shown, Console, Failure},
};
use std::{
    io::{self, BufRead, Read},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

/// The longest line that a signed text, or a header, may have.
const LINE: usize = 20000;
/// How much is read at once.
const PIECE: usize = 1 << 16;

/// Something to tell the person, or another program, from wherever it was found.
#[derive(Debug, PartialEq)]
pub enum Note {
    Log(String),
    Error(String),
    Status(&'static str),
}
impl Note {
    pub fn tell(self, con: &Console) {
        match self {
            Self::Log(text) => con.log(text),
            Self::Error(text) => con.error(text),
            Self::Status(text) => con.status(text),
        }
    }
}
/// The notes of all readers of one input, and what they found out about all of it.
#[derive(Clone, Default)]
pub struct Notes(Arc<Shared>);
#[derive(Default)]
struct Shared {
    notes: Mutex<Vec<Note>>,
    cut: AtomicBool,
    wrong: AtomicBool,
    around: AtomicBool,
}
impl Notes {
    /// The input ended before its data did.
    pub fn is_cut(&self) -> bool {
        self.0.cut.load(Ordering::Acquire)
    }
    pub fn set_cut(&self) {
        self.0.cut.store(true, Ordering::Release);
    }
    /// The input ends where the checksum of its data should be.
    fn ends(&self, at: &str) {
        self.add(Note::Error(format!("premature eof ({at})")));
    }
    /// The data is not what its checksum is for.
    pub fn is_wrong(&self) -> bool {
        self.0.wrong.load(Ordering::Acquire)
    }
    /// There is text in front of the blocks, between them, or behind them.
    pub fn has_text_around(&self) -> bool {
        self.0.around.load(Ordering::Acquire)
    }
    pub fn add(&self, note: Note) {
        if let Ok(mut own) = self.0.notes.lock() {
            // A hostile file has nothing to say after so many of them.
            if own.len() < 100 {
                own.push(note);
            }
        }
    }
    pub fn take(&self) -> Vec<Note> {
        let own = self.0.notes.lock();
        own.map_or(Vec::new(), |mut own| std::mem::take(&mut *own))
    }
}

/// A text that is signed as it stands: what its headers say.
#[derive(Clone, Debug, PartialEq)]
pub struct Clear {
    /// The hashes that a signature may use.
    pub hashes: Vec<Hash>,
    /// Whether every byte counts, the ends of lines too, and a dash in front of a line stands for
    /// itself.
    pub plain: bool,
}
/// What a line of a signed text is.
#[derive(Debug, PartialEq)]
pub enum Line {
    /// Its content, without the white space at its end if that does not count, and what ends it.
    Text(Vec<u8>, &'static [u8]),
    /// It is too long to be one.
    Long(Vec<u8>),
    /// The signatures come now.
    End,
}

#[derive(Debug, PartialEq)]
enum Mode {
    /// Nothing was read yet.
    Start,
    /// Packets as they are.
    Binary,
    /// Text around the blocks.
    Around,
    /// The lines of a block.
    Block,
    /// Lines of a signed text.
    Signed,
    /// Nothing comes any more.
    Over,
}
pub struct Armor {
    from: Box<dyn Read + Send>,
    raw: Vec<u8>,
    at: usize,
    ended: bool,
    mode: Mode,
    clear: Option<Clear>,
    plain: bool,
    out: Vec<u8>,
    given: usize,
    crc: u32,
    /// The digits that do not make three bytes yet.
    digits: u32,
    count: u8,
    /// Whether a line of the block begins here.
    starts: bool,
    /// What there is to say once all that came before it is taken.
    failure: Option<Failure>,
    notes: Notes,
    found: bool,
    /// Whether armor is looked for at all.
    looks: bool,
    /// The last bytes in front of an error go out as well, for who only wants the bytes.
    pub gives: bool,
}
const BEGIN: &[u8] = b"-----BEGIN PGP ";
const KINDS: [&str; 7] = [
    "MESSAGE",
    "PUBLIC KEY BLOCK",
    "SIGNATURE",
    "SIGNED MESSAGE",
    "ARMORED FILE",
    "PRIVATE KEY BLOCK",
    "SECRET KEY BLOCK",
];
/// The value of each digit, 64 for the sign that fills up, 65 for white space, and 255 for others.
const DIGITS: [u8; 256] = {
    let mut own = [255; 256];
    let all = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=";
    let mut at = 0;
    while at < all.len() {
        own[all[at] as usize] = at as u8;
        at += 1;
    }
    own[b' ' as usize] = 65;
    own[b'\t' as usize] = 65;
    own[b'\r' as usize] = 65;
    own[b'\n' as usize] = 65;
    own
};
/// Whether a byte can begin the packets of a file.
pub fn begins(first: u8) -> bool {
    let tag = match first {
        0xc0.. => first & 63,
        0x80.. => first >> 2 & 15,
        _ => return false,
    };
    matches!(tag, 1..=14 | 16..=20 | 61 | 63)
}
fn trimmed(line: &[u8]) -> &[u8] {
    let blank = |b: &&u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let end = line.iter().rev().take_while(blank).count();
    &line[..line.len() - end]
}
/// Without the blanks around it.
fn bare(mut own: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] | [rest @ .., b' ' | b'\t'] = own {
        own = rest;
    }
    own
}
fn quoted(line: &[u8]) -> String {
    let mut own = shown(trimmed(line));
    if line.ends_with(b"\n") {
        own.push_str("\\n");
    }
    own
}
impl Armor {
    pub fn new(from: Box<dyn Read + Send>, notes: Notes, looks: bool) -> Self {
        Self {
            from,
            raw: Vec::new(),
            at: 0,
            ended: false,
            mode: Mode::Start,
            clear: None,
            plain: false,
            out: Vec::new(),
            given: 0,
            crc: bu_crc::CRC24,
            digits: 0,
            count: 0,
            starts: true,
            failure: None,
            notes,
            found: false,
            looks,
            gives: false,
        }
    }
    /// Have something to read, unless the input is over.
    fn more(&mut self) -> io::Result<bool> {
        if self.at < self.raw.len() {
            return Ok(true);
        }
        self.read_on()
    }
    /// Read behind what is there.
    fn read_on(&mut self) -> io::Result<bool> {
        if self.ended {
            return Ok(false);
        }
        self.raw.drain(..self.at);
        self.at = 0;
        let had = self.raw.len();
        self.raw.resize(had + PIECE, 0);
        loop {
            let taken = self.from.read(&mut self.raw[had..]);
            if matches!(&taken, Err(e) if e.kind() == io::ErrorKind::Interrupted) {
                continue;
            }
            let size = taken.as_ref().map_or(0, |own| *own);
            self.raw.truncate(had + size);
            self.ended = size == 0;
            return taken.map(|own| own > 0);
        }
    }
    /// The next line with its end. One that is too long comes in parts.
    fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut looked = 0;
        loop {
            let rest = &self.raw[self.at..];
            let part = &rest[looked.min(rest.len())..rest.len().min(LINE)];
            let end = part.iter().position(|b| *b == b'\n');
            let size = match end {
                Some(end) => looked + end + 1,
                None if rest.len() >= LINE => LINE,
                None => {
                    looked = rest.len();
                    if self.read_on()? {
                        continue;
                    }
                    looked
                }
            };
            let line = self.raw[self.at..self.at + size].to_vec();
            self.at += size;
            return Ok(Some(line).filter(|own| !own.is_empty()));
        }
    }
    /// Go to the next block.
    fn seek(&mut self) -> io::Result<()> {
        let mut starts = true;
        while let Some(line) = self.line()? {
            let whole = line.ends_with(b"\n");
            let text = trimmed(&line);
            let own = text.strip_prefix(BEGIN).filter(|_| starts);
            starts = whole;
            let kind = own.and_then(|own| own.strip_suffix(b"-----"));
            let kind = kind.filter(|own| KINDS.iter().any(|one| one.as_bytes() == *own));
            let Some(kind) = kind else {
                if !text.is_empty() {
                    self.notes.0.around.store(true, Ordering::Release);
                }
                continue;
            };
            self.found = true;
            return self.headers(kind == KINDS[3].as_bytes());
        }
        self.mode = Mode::Over;
        if !self.found {
            self.notes
                .add(Note::Error("no valid OpenPGP data found.".into()));
            self.notes.add(Note::Status("NODATA 1"));
        }
        Ok(())
    }
    fn headers(&mut self, signed: bool) -> io::Result<()> {
        let mut clear = Clear {
            hashes: Vec::new(),
            plain: false,
        };
        loop {
            let Some(line) = self.line()? else { break };
            let own = trimmed(&line);
            if own.is_empty() {
                break;
            }
            let colon = own.windows(2).position(|own| own == b": ");
            // The name of a header has something in front of the colon.
            let colon = colon.or(own
                .iter()
                .position(|b| *b == b':')
                .filter(|at| at + 1 == own.len()));
            let Some(colon) = colon.filter(|at| *at > 0) else {
                let text = format!("invalid armor header: {}", quoted(&line));
                self.notes.add(Note::Error(text));
                if !signed {
                    // It may be the first line of the data.
                    self.raw.splice(self.at..self.at, line);
                }
                break;
            };
            let (name, value) = (&own[..colon], bare(&own[colon + 1..]));
            if signed {
                let names = value
                    .split(|b| *b == b',')
                    .map(|own| Hash::named(bare(own)));
                match name {
                    b"Hash" if names.clone().all(|own| own.is_some()) => {
                        clear.hashes.extend(names.flatten())
                    }
                    b"NotDashEscaped" => clear.plain = true,
                    _ => {
                        self.notes
                            .add(Note::Error("invalid clearsig header".into()));
                        break;
                    }
                }
            } else if !matches!(
                name,
                b"Version" | b"Comment" | b"MessageID" | b"Hash" | b"Charset" | b"NotDashEscaped"
            ) {
                let text = format!("unknown armor header: {}", quoted(own));
                self.notes.add(Note::Log(text));
            }
        }
        if signed {
            self.plain = clear.plain;
            self.clear = Some(clear);
            self.mode = Mode::Signed;
        } else {
            self.crc = bu_crc::CRC24;
            (self.digits, self.count, self.starts) = (0, 0, true);
            self.mode = Mode::Block;
        }
        Ok(())
    }
    /// A signed text that begins where the packets stopped.
    pub fn signed(&mut self) -> Option<Clear> {
        match self.mode {
            Mode::Signed => self.clear.take(),
            _ => None,
        }
    }
    /// The next line of the signed text.
    pub fn text(&mut self) -> io::Result<Line> {
        let Some(line) = self.line()? else {
            self.mode = Mode::Over;
            self.notes.set_cut();
            self.notes
                .add(Note::Error("no valid OpenPGP data found.".into()));
            self.notes.add(Note::Status("NODATA 1"));
            self.notes
                .add(Note::Error("cleartext signature without data".into()));
            return Ok(Line::End);
        };
        if let Some(own) = trimmed(&line).strip_prefix(b"-----") {
            if own == b"BEGIN PGP SIGNATURE-----" {
                self.headers(false)?;
                return Ok(Line::End);
            }
            let text = format!("unexpected armor: {}", quoted(&line));
            self.notes.add(Note::Log(text));
            self.mode = Mode::Over;
            if line.starts_with(BEGIN) {
                return Err(Failure::unexpected().into());
            }
            let next = self.line()?.unwrap_or_default();
            let text = format!("invalid armor header: {}", quoted(&next));
            self.notes.add(Note::Log(text));
            self.notes.add(Note::Status("BADARMOR"));
            return Err(Failure::armor().into());
        }
        let end: &[u8] = match &line[..] {
            [.., b'\r', b'\n'] => b"\r\n",
            [.., b'\n'] => b"\n",
            _ if line.len() >= LINE => return Ok(Line::Long(line)),
            _ => b"",
        };
        let mut own = line;
        own.truncate(match self.plain {
            true => own.len() - end.len(),
            false => trimmed(&own).len(),
        });
        Ok(Line::Text(own, end))
    }
    /// Take bytes from the digits of a block.
    fn decode(&mut self) -> io::Result<()> {
        self.out.clear();
        self.given = 0;
        while self.out.is_empty() {
            if !self.more()? {
                // The end of the data is missing.
                self.notes.set_cut();
                self.notes
                    .add(Note::Error("no valid OpenPGP data found.".into()));
                self.notes.add(Note::Status("NODATA 1"));
                self.mode = Mode::Over;
                return Ok(());
            }
            let raw = &self.raw[self.at..];
            let mut at = 0;
            let mut over = false;
            while at < raw.len() {
                if self.count == 0 {
                    // Whole groups of four digits at once.
                    let rest = &raw[at..];
                    let line = rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
                    let start = self.out.len();
                    self.out.resize(start + line / 4 * 3, 0);
                    let groups = rest[..line].chunks_exact(4);
                    let mut whole = 0;
                    for (four, out) in groups.zip(self.out[start..].chunks_exact_mut(3)) {
                        let [a, b, c, d] = [0, 1, 2, 3].map(|n| DIGITS[usize::from(four[n])]);
                        if a | b | c | d > 63 {
                            break;
                        }
                        out[0] = a << 2 | b >> 4;
                        out[1] = b << 4 | c >> 2;
                        out[2] = c << 6 | d;
                        whole += 1;
                    }
                    at += whole * 4;
                    self.out.truncate(start + whole * 3);
                    if at == raw.len() {
                        break;
                    }
                }
                let b = raw[at];
                let first = at.checked_sub(1).map_or(self.starts, |at| raw[at] == b'\n');
                // A line with a dash in front ends the block, whatever it says.
                if b == b'-' && first {
                    // Neither a sign that fills up nor a checksum says that this is all.
                    self.notes
                        .add(Note::Error("no valid OpenPGP data found.".into()));
                    self.notes.add(Note::Status("NODATA 1"));
                    over = true;
                    break;
                }
                match DIGITS[usize::from(b)] {
                    64 => {
                        over = true;
                        break;
                    }
                    65 => {}
                    255 => {
                        let text = format!("invalid radix64 character {b:02X} skipped");
                        self.notes.add(Note::Error(text));
                    }
                    digit => {
                        self.digits = self.digits << 6 | u32::from(digit);
                        self.count += 1;
                        if self.count == 4 {
                            self.out.extend(&self.digits.to_be_bytes()[1..]);
                            (self.digits, self.count) = (0, 0);
                        }
                    }
                }
                at += 1;
            }
            self.starts = at.checked_sub(1).map_or(self.starts, |at| raw[at] == b'\n');
            self.at += at;
            if over {
                let last = (self.digits << (24 - 6 * u32::from(self.count).min(4))).to_be_bytes();
                let size = usize::from(self.count.saturating_sub(1));
                self.out.extend(&last[1..1 + size]);
            }
            self.crc = bu_crc::crc24(self.crc, &self.out);
            if over {
                // A single digit is less than a byte, and nobody signed it.
                let is_odd = self.count == 1;
                self.tail()?;
                if is_odd && self.failure.is_none() {
                    let text = "invalid armor: there is a digit too many";
                    self.notes.add(Note::Error(text.into()));
                    self.fail();
                }
                return Ok(());
            }
        }
        Ok(())
    }
    /// The checksum, if there is one, and the last line of a block.
    fn tail(&mut self) -> io::Result<()> {
        self.mode = Mode::Around;
        let whole =
            |own: &[u8]| own.len() > 3 && own[..4].iter().all(|b| DIGITS[usize::from(*b)] < 64);
        loop {
            let Some(line) = self.line()? else {
                self.notes.ends("no CRC");
                break;
            };
            let own = trimmed(&line);
            let is_last = !line.ends_with(b"\n") && line.len() < LINE;
            // What is left of the line with the last digits.
            let sum = checksum(own, self.count);
            if own.starts_with(b"--") {
                break;
            }
            match sum {
                // The input ends within the checksum, or right behind it.
                Some(sum) if is_last && !sum.is_empty() => {
                    self.notes.ends("in CRC");
                    self.fail();
                    break;
                }
                Some(sum) if whole(sum) => {
                    let told = sum[..4]
                        .iter()
                        .fold(0, |n, b| n << 6 | u32::from(DIGITS[usize::from(*b)]));
                    if told != self.crc {
                        let text = format!("CRC error; {:06X} - {told:06X}", self.crc);
                        self.notes.add(Note::Error(text));
                        self.fail();
                    }
                    self.last()?;
                    break;
                }
                sum if sum.map_or(own.iter().any(|b| *b != b'='), |own| !own.is_empty()) => {
                    self.notes.add(Note::Error("malformed CRC".into()));
                    self.fail();
                    self.last()?;
                    break;
                }
                _ => {}
            }
            // The next one has the checksum alone.
            self.count = 0;
        }
        Ok(())
    }
    /// Nothing of the data counts.
    fn fail(&mut self) {
        if !self.gives {
            self.out.clear();
        }
        self.notes.0.wrong.store(true, Ordering::Release);
        self.failure = Some(Failure::armor());
    }
    /// Pass the last line, unless it is another one.
    fn last(&mut self) -> io::Result<()> {
        let line = self.line()?.unwrap_or_default();
        if !line.starts_with(b"-----END") {
            self.raw.splice(self.at..self.at, line);
        }
        Ok(())
    }
    fn prepare(&mut self) -> io::Result<()> {
        if self.given < self.out.len() {
            return Ok(());
        }
        loop {
            if let Some(own) = self.failure.take() {
                self.mode = Mode::Over;
                return Err(own.into());
            }
            match self.mode {
                Mode::Start => {
                    // An empty input has nothing wrong in it.
                    let found = self.more()?;
                    let first = self.raw.first().copied().unwrap_or(0);
                    self.mode = match !self.looks || !found || begins(first) {
                        true => Mode::Binary,
                        false => Mode::Around,
                    };
                }
                Mode::Binary | Mode::Signed | Mode::Over => return Ok(()),
                Mode::Around => self.seek()?,
                Mode::Block => {
                    self.decode()?;
                    if !self.out.is_empty() {
                        return Ok(());
                    }
                }
            }
        }
    }
}
/// The checksum in a line that comes behind `count` digits of the last group.
fn checksum(line: &[u8], count: u8) -> Option<&[u8]> {
    let fills = match count {
        2 => 2,
        3 => 1,
        _ => 0,
    };
    let signs = line.iter().take_while(|b| **b == b'=').count();
    (signs > fills).then(|| &line[fills + 1..])
}
impl BufRead for Armor {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.prepare()?;
        if self.mode == Mode::Binary {
            self.more()?;
            return Ok(&self.raw[self.at..]);
        }
        Ok(&self.out[self.given..])
    }
    fn consume(&mut self, size: usize) {
        match self.mode {
            Mode::Binary => self.at += size,
            _ => self.given += size,
        }
    }
}
impl Read for Armor {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let from = self.fill_buf()?;
        let size = from.len().min(to.len());
        to[..size].copy_from_slice(&from[..size]);
        self.consume(size);
        Ok(size)
    }
}

/// What a program writes as armor.
pub struct Writer {
    kind: &'static str,
    left: Vec<u8>,
    crc: u32,
}
impl Writer {
    /// The first lines go to `out`.
    pub fn new(kind: &'static str, headers: &[String], out: &mut Vec<u8>) -> Self {
        out.extend(format!("-----BEGIN PGP {kind}-----\n").bytes());
        for own in headers {
            out.extend(own.bytes());
            out.push(b'\n');
        }
        out.push(b'\n');
        let (left, crc) = (Vec::new(), bu_crc::CRC24);
        Self { kind, left, crc }
    }
    pub fn add(&mut self, raw: &[u8], out: &mut Vec<u8>) {
        self.crc = bu_crc::crc24(self.crc, raw);
        self.left.extend(raw);
        let size = self.left.len() / 48 * 48;
        for line in self.left[..size].chunks(48) {
            encode(line, out);
            out.push(b'\n');
        }
        self.left.drain(..size);
    }
    pub fn finish(self, out: &mut Vec<u8>) {
        if !self.left.is_empty() {
            encode(&self.left, out);
            out.push(b'\n');
        }
        out.push(b'=');
        encode(&self.crc.to_be_bytes()[1..], out);
        out.extend(format!("\n-----END PGP {}-----\n", self.kind).bytes());
    }
}
pub fn encode(raw: &[u8], out: &mut Vec<u8>) {
    const ALL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for own in raw.chunks(3) {
        let n = own.iter().fold(0, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - own.len()));
        for at in 0..4 {
            out.push(match at <= own.len() {
                true => ALL[(n >> (18 - 6 * at) & 63) as usize],
                false => b'=',
            });
        }
    }
}
