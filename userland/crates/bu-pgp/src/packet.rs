//! The packets of OpenPGP one after the other (RFC 9580, 4 and 5), from an input that may be
//! damaged or hostile: whatever it says, no packet takes more memory than [`MOST`], and packets
//! are in no more than [`DEPTH`] others.
use crate::{
    armor::{Armor, Clear, Line, Note, Notes},
    pipe::{pipe, Giver, Taker},
    say::{Failure, Result},
};
use std::{
    io::{self, BufRead, Read, Write},
    thread,
};

/// The most bytes of a packet that has to be there as a whole.
pub const MOST: usize = 4 << 20;
/// How deep compressed packets may be in each other.
const DEPTH: usize = 32;

pub mod tag {
    pub const SESSION_KEY: u8 = 1;
    pub const SIGNATURE: u8 = 2;
    pub const PASSPHRASE: u8 = 3;
    pub const ONE_PASS: u8 = 4;
    pub const SECRET_KEY: u8 = 5;
    pub const PUBLIC_KEY: u8 = 6;
    pub const SECRET_SUBKEY: u8 = 7;
    pub const COMPRESSED: u8 = 8;
    pub const ENCRYPTED: u8 = 9;
    pub const MARKER: u8 = 10;
    pub const LITERAL: u8 = 11;
    pub const TRUST: u8 = 12;
    pub const USER_ID: u8 = 13;
    pub const PUBLIC_SUBKEY: u8 = 14;
    pub const OLD_COMMENT: u8 = 16;
    pub const ATTRIBUTE: u8 = 17;
    pub const PROTECTED: u8 = 18;
    pub const CHECK: u8 = 19;
    pub const AEAD: u8 = 20;
    pub const COMMENT: u8 = 61;
    pub const CONTROL: u8 = 63;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Known(u64),
    Partial,
    /// Up to the end of the input.
    Whole,
}
/// What is in front of a packet.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub offset: u64,
    pub first: u8,
    pub tag: u8,
    /// The bytes that it has itself.
    pub length: usize,
    pub size: Size,
}
#[derive(Debug, PartialEq)]
pub enum Content {
    Bytes(Vec<u8>),
    /// The input ended before the packet did.
    Cut(Vec<u8>),
    /// It is taken piece by piece.
    Stream,
}
pub struct Packet {
    pub header: Header,
    pub content: Content,
}

/// What packets come from.
enum Below {
    Armor(Box<Armor>),
    Deep(Box<dyn BufRead + Send>),
}
impl Below {
    fn reader(&mut self) -> &mut dyn BufRead {
        match self {
            Self::Armor(own) => own,
            Self::Deep(own) => own,
        }
    }
}
/// What is left of the content of a packet.
struct Rest {
    left: u64,
    kind: Kind,
}
#[derive(PartialEq)]
enum Kind {
    Last,
    /// Another length comes behind these bytes.
    Partial,
    Whole,
}
/// An input, and how many bytes of it are gone.
struct Input {
    below: Below,
    offset: u64,
}
impl Input {
    fn byte(&mut self) -> io::Result<Option<u8>> {
        loop {
            let first = match self.below.reader().fill_buf() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                own => own?.first().copied(),
            };
            self.consume(usize::from(first.is_some()));
            return Ok(first);
        }
    }
    fn need(&mut self) -> io::Result<u8> {
        self.byte()?.ok_or(io::ErrorKind::UnexpectedEof.into())
    }
    fn number(&mut self, bytes: usize) -> io::Result<u64> {
        (0..bytes).try_fold(0, |n, _| Ok(n << 8 | u64::from(self.need()?)))
    }
    fn consume(&mut self, size: usize) {
        self.below.reader().consume(size);
        self.offset += size as u64;
    }
    /// The length of a new packet, or of one more part.
    fn new_length(&mut self) -> io::Result<Rest> {
        let last = |left| Rest {
            left,
            kind: Kind::Last,
        };
        Ok(match self.need()? {
            first @ 0..=191 => last(first.into()),
            first @ 192..=223 => last((u64::from(first) - 192 << 8) + 192 + self.number(1)?),
            255 => last(self.number(4)?),
            first => Rest {
                left: 1 << (first & 31),
                kind: Kind::Partial,
            },
        })
    }
    /// Some bytes of a packet. None are the end of it, or of the input.
    fn some(&mut self, rest: &mut Rest) -> io::Result<&[u8]> {
        while rest.left == 0 && rest.kind == Kind::Partial {
            *rest = self.new_length()?;
        }
        if rest.left == 0 && rest.kind == Kind::Last {
            return Ok(&[]);
        }
        let all = self.below.reader().fill_buf()?;
        let size = match rest.kind {
            Kind::Whole => all.len(),
            _ => all.len().min(rest.left.try_into().unwrap_or(usize::MAX)),
        };
        if size == 0 && rest.kind != Kind::Whole {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(&all[..size])
    }
    fn take(&mut self, rest: &mut Rest, size: usize) {
        self.consume(size);
        rest.left = rest.left.saturating_sub(size as u64);
    }
}
/// The content of a packet as a reader of its own.
struct Inside {
    input: Input,
    rest: Rest,
    /// Tells of what is behind the packet, which has no good reason to be there.
    alone: Option<Notes>,
    /// The packet is encrypted, and not only compressed.
    sealed: bool,
}
impl Inside {
    /// Read what is behind the packet, which is of no use, but may tell that the input is damaged.
    fn pass(&mut self) -> io::Result<()> {
        loop {
            let next = self.input.below.reader().fill_buf()?;
            if next.is_empty() {
                return Ok(());
            }
            let (size, counts) = (next.len(), self.sealed || has_packet(next));
            self.left_out(counts);
            self.input.consume(size);
        }
    }
    /// The same from the end of compressed data on, which can come before that of the packet.
    fn pass_all(&mut self) -> io::Result<()> {
        loop {
            let next = self.input.some(&mut self.rest)?;
            if next.is_empty() {
                return self.pass();
            }
            let (size, counts) = (next.len(), has_packet(next));
            self.left_out(counts);
            self.input.take(&mut self.rest, size);
        }
    }
    /// Tell once of what `counts`.
    fn left_out(&mut self, counts: bool) {
        if let Some(notes) = self.alone.take_if(|_| counts) {
            let kind = if self.sealed {
                "encrypted"
            } else {
                "compressed"
            };
            notes.add(Note::Error(format!(
                "WARNING: what is behind the {kind} data is left out"
            )));
        }
    }
}
/// Whether a packet can begin somewhere in these bytes. Zeros and ends of lines are none.
fn has_packet(raw: &[u8]) -> bool {
    raw.iter().any(|own| *own > 127)
}
impl BufRead for Inside {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.input.some(&mut self.rest)?.is_empty() {
            self.pass()?;
            return Ok(&[]);
        }
        self.input.some(&mut self.rest)
    }
    fn consume(&mut self, size: usize) {
        self.input.take(&mut self.rest, size);
    }
}
impl Read for Inside {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        copied(self, to)
    }
}
pub(crate) fn copied(from: &mut impl BufRead, to: &mut [u8]) -> io::Result<usize> {
    let own = from.fill_buf()?;
    let size = own.len().min(to.len());
    to[..size].copy_from_slice(&own[..size]);
    from.consume(size);
    Ok(size)
}
/// How much a thread gives at once.
const LARGE: usize = 1 << 17;
/// A reader that a thread reads ahead of whoever needs the bytes, once there are many of them.
pub(crate) struct Ahead {
    own: Option<Box<dyn BufRead + Send>>,
    seen: usize,
    later: Option<Unpacked>,
}
impl Ahead {
    pub fn new(own: Box<dyn BufRead + Send>) -> Self {
        Self {
            own: Some(own),
            seen: 0,
            later: None,
        }
    }
    fn begin(&mut self) -> io::Result<()> {
        let Some(mut from) = self.own.take() else {
            return Ok(());
        };
        let (mut to, pieces) = pipe(6, LARGE);
        let work = move || loop {
            let mut piece = to.piece();
            let next = match from.fill_buf() {
                Ok([]) => return,
                Ok(own) => {
                    piece.extend(&own[..own.len().min(LARGE)]);
                    Ok(piece)
                }
                Err(e) => Err(e),
            };
            let size = next.as_ref().map_or(0, Vec::len);
            if !to.give(next) || size == 0 {
                return;
            }
            from.consume(size);
        };
        thread::Builder::new().spawn(work)?;
        self.later = Some(Unpacked {
            from: pieces,
            piece: Vec::new(),
            at: 0,
        });
        Ok(())
    }
}
impl BufRead for Ahead {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.seen >= 1 << 20 {
            self.begin()?;
        }
        match (&mut self.own, &mut self.later) {
            (Some(own), _) => own.fill_buf(),
            (_, Some(own)) => own.fill_buf(),
            _ => Ok(&[]),
        }
    }
    fn consume(&mut self, size: usize) {
        self.seen = self.seen.saturating_add(size);
        match (&mut self.own, &mut self.later) {
            (Some(own), _) => own.consume(size),
            (_, Some(own)) => own.consume(size),
            _ => {}
        }
    }
}
impl Read for Ahead {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        copied(self, to)
    }
}
/// What a thread unpacks, piece by piece.
struct Unpacked {
    from: Taker,
    piece: Vec<u8>,
    at: usize,
}
impl BufRead for Unpacked {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while self.at == self.piece.len() {
            let Some(next) = self.from.take() else { break };
            let old = std::mem::replace(&mut self.piece, next?);
            self.from.done(old);
            self.at = 0;
        }
        Ok(&self.piece[self.at..])
    }
    fn consume(&mut self, size: usize) {
        self.at += size;
    }
}
impl Read for Unpacked {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        copied(self, to)
    }
}
/// The other end of it. Without anybody who takes the pieces, there is an error, which ends the
/// thread.
struct Pieces {
    to: Giver,
    piece: Vec<u8>,
}
impl Write for Pieces {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        self.piece.extend(raw);
        if self.piece.len() >= LARGE {
            self.flush()?;
        }
        Ok(raw.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if !self.to.give(Ok(std::mem::take(&mut self.piece))) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.piece = self.to.piece();
        Ok(())
    }
}
fn unpack(mut from: Inside, algorithm: u8, notes: Notes) -> io::Result<Unpacked> {
    let (mut to, pieces) = pipe(8, LARGE + LARGE / 2);
    let work = move || {
        let piece = to.piece();
        let mut out = Pieces { to, piece };
        let mut work = bu_flate::Work::default();
        let done = match algorithm {
            3 => {
                let mut meter = bu_bzip2::Meter::default();
                let done = bu_bzip2::decode(&mut from, &mut out, &mut meter);
                done.map(drop)
                    .map_err(|e| ("bzip2", format!("{e:?}").to_lowercase()))
            }
            _ => {
                let format = match algorithm {
                    1 => bu_flate::Format::Raw,
                    _ => bu_flate::Format::Zlib,
                };
                let done = bu_flate::decode(&mut from, &mut out, format, &mut work);
                match done {
                    // What was cut off is missed where it is needed.
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                        notes.set_cut();
                        Ok(())
                    }
                    done => done.map(drop).map_err(|e| ("zlib inflate", e.to_string())),
                }
            }
        };
        let _ = out.flush();
        let good = done.is_ok();
        if let Err((name, why)) = done {
            notes.add(Note::Error(format!("{name} problem: {why}")));
            notes.add(Note::Status("ERROR zlib.inflate 33554521"));
            out.to.give(Err(Failure::bad_data().into()));
        }
        // The end of the thread tells the end of the packets, so this comes first. Only at its end
        // is it known whether encrypted data are whole.
        let _ = match good {
            true => from.pass_all(),
            false => io::copy(&mut from, &mut io::sink()).map(drop),
        };
    };
    thread::Builder::new().spawn(work)?;
    Ok(Unpacked {
        from: pieces,
        piece: Vec::new(),
        at: 0,
    })
}

pub struct Packets {
    /// None between two of them, when the first one is gone.
    input: Option<Input>,
    rest: Option<Rest>,
    depth: usize,
    pub notes: Notes,
    /// Whether the input is over, as far as anybody can tell.
    over: bool,
    /// What somebody looked at before its time.
    held: Option<Result<Option<Packet>>>,
}
impl Packets {
    /// `looks` for armor, unless the input is known to have none.
    pub fn new(from: Box<dyn Read + Send>, looks: bool) -> Self {
        let notes = Notes::default();
        let armor = Armor::new(from, notes.clone(), looks);
        Self {
            input: Some(Input {
                below: Below::Armor(Box::new(armor)),
                offset: 0,
            }),
            rest: None,
            depth: 0,
            notes,
            over: false,
            held: None,
        }
    }
    /// The tag of the next packet, which stays the next one.
    pub fn peek(&mut self) -> Option<u8> {
        let next = self.next();
        let tag = next
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .map(|own| own.header.tag);
        self.held = Some(next);
        tag
    }
    fn input(&mut self) -> io::Result<&mut Input> {
        self.input
            .as_mut()
            .ok_or(io::ErrorKind::UnexpectedEof.into())
    }
    /// A signed text that begins here.
    pub fn signed(&mut self) -> Option<Clear> {
        match &mut self.input.as_mut()?.below {
            Below::Armor(own) => own.signed(),
            Below::Deep(_) => None,
        }
    }
    pub fn text(&mut self) -> Result<Line> {
        match &mut self.input()?.below {
            Below::Armor(own) => Ok(own.text()?),
            Below::Deep(_) => Ok(Line::End),
        }
    }
    /// The next packet, behind what is left of the last one. None is the end of the packets: a
    /// signed text may come then.
    pub fn next(&mut self) -> Result<Option<Packet>> {
        if let Some(own) = self.held.take() {
            return own;
        }
        while self.rest.is_some() {
            if self.piece()?.is_none() {
                self.rest = None;
            }
        }
        if self.over {
            return Ok(None);
        }
        let input = self.input()?;
        let offset = input.offset;
        let Some(first) = input.byte()? else {
            return Ok(None);
        };
        let cut = |e: io::Error| match e.kind() {
            io::ErrorKind::UnexpectedEof => Failure::invalid_packet(),
            _ => e.into(),
        };
        let (tag, size) = match first {
            0..=127 => {
                self.notes.add(Note::Error(format!(
                    "[don't know]: invalid packet (ctb={first:02x})"
                )));
                return Err(Failure::invalid_packet());
            }
            128..=191 => {
                let size = match first & 3 {
                    3 => Rest {
                        left: 0,
                        kind: Kind::Whole,
                    },
                    own => Rest {
                        left: input.number(1 << own).map_err(cut)?,
                        kind: Kind::Last,
                    },
                };
                (first >> 2 & 15, size)
            }
            _ => (first & 63, input.new_length().map_err(cut)?),
        };
        let header = Header {
            offset,
            first,
            tag,
            length: (input.offset - offset) as usize,
            size: match size.kind {
                Kind::Last => Size::Known(size.left),
                Kind::Partial => Size::Partial,
                Kind::Whole => Size::Whole,
            },
        };
        self.rest = Some(size);
        let streams = matches!(
            tag,
            tag::COMPRESSED | tag::LITERAL | tag::ENCRYPTED | tag::PROTECTED | tag::AEAD
        );
        // Only what holds data can leave open how long it is.
        let open = match header.size {
            _ if streams => None,
            Size::Whole => Some("indeterminate length for invalid packet type"),
            Size::Partial => Some("partial length invalid for packet type"),
            Size::Known(_) => None,
        };
        if let Some(why) = open {
            let text = format!("[don't know]: {why} {tag}");
            self.notes.add(Note::Error(text));
            return Err(Failure::invalid_packet());
        }
        let content = if streams {
            Content::Stream
        } else {
            let (own, whole) = self.bytes(MOST + 1)?;
            if own.len() > MOST {
                let text = format!("packet({tag}) too large");
                self.notes.add(Note::Error(text));
                return Err(Failure::invalid_packet());
            }
            match whole {
                true => Content::Bytes(own),
                false => Content::Cut(own),
            }
        };
        Ok(Some(Packet { header, content }))
    }
    /// So many bytes of the packet or fewer, and whether they are there.
    pub fn bytes(&mut self, most: usize) -> Result<(Vec<u8>, bool)> {
        let mut own = Vec::new();
        while own.len() < most {
            let (Some(input), Some(rest)) = (&mut self.input, &mut self.rest) else {
                break;
            };
            match input.some(rest) {
                Ok([]) => break,
                Ok(raw) => {
                    let size = raw.len().min(most - own.len());
                    own.extend(&raw[..size]);
                    input.take(rest, size);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    self.end();
                    return Ok((own, false));
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok((own, true))
    }
    fn end(&mut self) {
        self.rest = None;
        self.over = true;
    }
    /// Give the next bytes of the packet away. False is the end of it.
    pub fn pass(&mut self, mut to: impl FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        let (Some(input), Some(rest)) = (&mut self.input, &mut self.rest) else {
            return Ok(false);
        };
        let raw = match input.some(rest) {
            Ok([]) => {
                self.rest = None;
                return Ok(false);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(true),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                self.end();
                return Ok(false);
            }
            own => own?,
        };
        let size = raw.len();
        to(raw)?;
        input.take(rest, size);
        Ok(true)
    }
    fn piece(&mut self) -> Result<Option<()>> {
        Ok(self.pass(|_| Ok(()))?.then_some(()))
    }
    /// Whether the input ended within a packet.
    pub fn is_cut(&self) -> bool {
        self.over
    }
    /// Whether all of the input was there, as far as it was read.
    pub fn is_whole(&self) -> bool {
        !(self.over || self.notes.is_cut() || self.notes.is_wrong())
    }
    /// Go on with the packets in a compressed one, whose algorithm is `algorithm`. What comes
    /// behind it is of no interest.
    pub fn enter(&mut self, algorithm: u8) -> Result<()> {
        if algorithm > 3 {
            return Err(Failure::new("Unknown compression algorithm", 20));
        }
        self.depth += 1;
        if self.depth > DEPTH {
            self.notes.add(Note::Error(
                "input data with too deeply nested packets".into(),
            ));
            self.notes.add(Note::Status("UNEXPECTED 1"));
            return Err(Failure::bad_data());
        }
        // Packets that are not compressed at all stand for themselves.
        if let (
            0,
            Some(Rest {
                kind: Kind::Last | Kind::Whole,
                ..
            }),
        ) = (algorithm, &self.rest)
        {
            self.rest = None;
            return Ok(());
        }
        let (Some(input), Some(rest)) = (self.input.take(), self.rest.take()) else {
            return Err(Failure::invalid_packet());
        };
        let offset = input.offset;
        let inside = Inside {
            input,
            rest,
            alone: Some(self.notes.clone()),
            sealed: false,
        };
        let below: Box<dyn BufRead + Send> = match algorithm {
            0 => Box::new(inside),
            _ => Box::new(unpack(inside, algorithm, self.notes.clone())?),
        };
        self.input = Some(Input {
            below: Below::Deep(below),
            offset,
        });
        Ok(())
    }
    /// Go on with the packets in one that is encrypted, which `opens` makes a reader of. It says as
    /// well how many bytes are in front of them.
    pub fn enter_with(
        &mut self,
        opens: impl FnOnce(Box<dyn BufRead + Send>) -> Result<(Box<dyn BufRead + Send>, usize)>,
    ) -> Result<()> {
        let (Some(input), Some(rest)) = (self.input.take(), self.rest.take()) else {
            return Err(Failure::invalid_packet());
        };
        let offset = input.offset;
        let inside = Inside {
            input,
            rest,
            alone: Some(self.notes.clone()),
            sealed: true,
        };
        let (own, gone) = opens(Box::new(inside))?;
        self.input = Some(Input {
            below: Below::Deep(Box::new(Ahead::new(own))),
            offset: offset + gone as u64,
        });
        Ok(())
    }
    /// The next bytes of the packet, which stay the next ones. Fewer where they are not at hand.
    pub fn ahead(&mut self, most: usize) -> &[u8] {
        let (Some(input), Some(rest)) = (&mut self.input, &mut self.rest) else {
            return &[];
        };
        let own = input.some(rest).unwrap_or(&[]);
        &own[..own.len().min(most)]
    }
    /// Give all that comes away as it is, without a look at the packets.
    pub fn rest(&mut self, to: &mut dyn Write) -> Result<()> {
        io::copy(self.input()?.below.reader(), to)?;
        Ok(())
    }
    /// Read the input to its end, whatever is in it.
    pub fn drain(&mut self) {
        self.held = None;
        let Some(input) = &mut self.input else { return };
        let _ = io::copy(input.below.reader(), &mut io::sink());
    }
}

/// Bytes that are taken from the front.
#[derive(Clone, Copy)]
pub struct Bytes<'a>(pub &'a [u8]);
impl<'a> Bytes<'a> {
    pub fn take(&mut self, size: usize) -> Option<&'a [u8]> {
        let (own, rest) = self.0.split_at_checked(size)?;
        self.0 = rest;
        Some(own)
    }
    pub fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|own| own[0])
    }
    pub fn short(&mut self) -> Option<u16> {
        self.take(2).map(|own| u16::from_be_bytes([own[0], own[1]]))
    }
    pub fn word(&mut self) -> Option<u32> {
        let own = self.take(4)?;
        Some(own.iter().fold(0, |n, b| n << 8 | u32::from(*b)))
    }
    /// A number with its bits in front, and those bits.
    pub fn number(&mut self) -> Option<(usize, &'a [u8])> {
        let bits = usize::from(self.short()?);
        Some((bits, self.take(bits.div_ceil(8))?))
    }
}
/// A packet as it is written: in the old form, which every program reads.
pub fn written(tag: u8, body: &[u8], out: &mut Vec<u8>) {
    let size = body.len();
    if tag > 15 {
        out.push(0xc0 | tag);
        match size {
            0..=191 => out.push(size as u8),
            192..=8383 => {
                let over = size - 192;
                out.extend([(over >> 8) as u8 + 192, over as u8]);
            }
            _ => {
                out.push(255);
                out.extend((size as u32).to_be_bytes());
            }
        }
    } else {
        let first = 0x80 | tag << 2;
        match size {
            0..=0xff => out.extend([first, size as u8]),
            0x100..=0xffff => {
                out.push(first | 1);
                out.extend((size as u16).to_be_bytes());
            }
            _ => {
                out.push(first | 2);
                out.extend((size as u32).to_be_bytes());
            }
        }
    }
    out.extend(body);
}

/// What a one-pass packet promises (RFC 9580, 5.4).
#[derive(Debug, PartialEq)]
pub struct OnePass {
    pub version: u8,
    pub class: u8,
    pub hash: u8,
    pub algorithm: u8,
    pub issuer: [u8; 8],
    pub last: u8,
}
impl OnePass {
    pub fn read(raw: &[u8]) -> std::result::Result<Self, String> {
        let mut own = Bytes(raw);
        if raw.len() < 13 {
            return Err("packet(4) too short".into());
        }
        let mut next = || own.byte().unwrap_or(0);
        let version = next();
        if version != 3 {
            return Err(format!("onepass_sig with unknown version {version}"));
        }
        let [class, hash, algorithm] = [next(), next(), next()];
        Ok(Self {
            version,
            class,
            hash,
            algorithm,
            issuer: [(); 8].map(|()| next()),
            last: next(),
        })
    }
}
/// What a literal packet says about its data (RFC 9580, 5.9).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Literal {
    pub mode: u8,
    pub name: Vec<u8>,
    pub time: u32,
    /// What a signature of version 5 has as well.
    pub head: Vec<u8>,
}
impl Packets {
    pub fn literal(&mut self, size: Size) -> Result<Literal> {
        let mut head = self.bytes(2)?.0;
        let name = usize::from(head.get(1).copied().unwrap_or(0));
        head.extend(self.bytes(name + 4)?.0);
        if head.len() < 6 + name {
            let told = match size {
                Size::Known(own) => format!(" ({own})"),
                _ => String::new(),
            };
            self.notes
                .add(Note::Error(format!("packet(11) too short{told}")));
            return Err(Failure::invalid_packet());
        }
        let time = Bytes(&head[2 + name..]).word().unwrap_or(0);
        Ok(Literal {
            mode: head[0],
            name: head[2..2 + name].to_vec(),
            time,
            head,
        })
    }
}
