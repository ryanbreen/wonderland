//! Line breaks, byte order marks, and code pages, on a stream of any length.
use bu_locale::charset::Charset;
use std::io::{self, Read, Write};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Gb18030,
}

impl Encoding {
    pub(crate) const MARKED: [Self; 4] = [Self::Utf8, Self::Utf16Le, Self::Utf16Be, Self::Gb18030];

    pub(crate) fn mark(self) -> &'static [u8] {
        match self {
            Self::Utf8 => b"\xef\xbb\xbf",
            Self::Utf16Le => b"\xff\xfe",
            Self::Utf16Be => b"\xfe\xff",
            Self::Gb18030 => b"\x84\x31\x95\x33",
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf16Le => "UTF-16LE",
            Self::Utf16Be => "UTF-16BE",
            Self::Gb18030 => "GB18030",
        }
    }
    pub(crate) fn is_wide(self) -> bool {
        matches!(self, Self::Utf16Le | Self::Utf16Be)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Break {
    Dos,
    Unix,
    Mac,
}

impl Break {
    fn text(self) -> &'static [u8] {
        match self {
            Self::Dos => b"\r\n",
            Self::Unix => b"\n",
            Self::Mac => b"\r",
        }
    }
}

/// What becomes of the bytes from 128 on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum High {
    Keep,
    Space,
    /// Between Latin-1 and the numbered page of `PAGES`.
    Page(usize),
}

pub(crate) const PAGES: [&str; 6] = ["1252", "437", "850", "860", "863", "865"];

impl High {
    /// A character that the other set lacks becomes a period.
    fn table(self, to_dos: bool) -> Option<[u8; 256]> {
        let mut table: [u8; 256] = std::array::from_fn(|b| b as u8);
        match self {
            Self::Keep => return None,
            Self::Space => table[128..].fill(b' '),
            Self::Page(page) => {
                let Some(Charset::Single(_, page)) = Charset::parse(PAGES[page]) else {
                    unreachable!("each page has a table")
                };
                table[128..].fill(b'.');
                for (at, &c) in page.iter().enumerate() {
                    if (0xa0..=0xff).contains(&c) {
                        let (dos, latin) = (at + 128, usize::from(c));
                        if to_dos {
                            table[latin] = dos as u8;
                        } else {
                            table[dos] = latin as u8;
                        }
                    }
                }
            }
        }
        Some(table)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct How {
    pub from: Break,
    pub to: Break,
    pub force: bool,
    pub keep_mark: bool,
    pub add_mark: bool,
    pub double: bool,
    pub add_eol: bool,
    pub keep_wide: bool,
    /// The encoding of a file of UTF-16 without a mark.
    pub assume: Option<Encoding>,
    pub high: High,
}

#[derive(Default, Debug)]
pub(crate) struct Report {
    pub mark: Option<Encoding>,
    pub wrote: Option<Encoding>,
    /// The kind of UTF-16 that the input was.
    pub wide: Option<Encoding>,
    pub added: bool,
    /// Whether the last line has no end.
    pub is_open: bool,
    pub binary: bool,
    pub ended: Option<Break>,
    pub dos: u64,
    pub unix: u64,
    pub mac: u64,
}

impl Report {
    pub(crate) fn count(&self, kind: Break) -> u64 {
        match kind {
            Break::Dos => self.dos,
            Break::Unix => self.unix,
            Break::Mac => self.mac,
        }
    }
}

#[derive(Debug)]
pub(crate) enum Stop {
    Read(io::Error),
    Write(io::Error),
    Binary {
        symbol: u16,
        wide: bool,
        line: u64,
    },
    /// UTF-16 that is not text, with the reason.
    Wide(&'static str, u64),
}

const MISSING_LOW: &str = "Invalid surrogate pair. Missing low surrogate.";
const MISSING_HIGH: &str = "Invalid surrogate pair. Missing high surrogate.";
const CUT: &str = "Invalid UTF-16. The last character has one byte.";

trait Unit: Copy + From<u8> + Into<u16> + PartialEq {}
impl Unit for u8 {}
impl Unit for u16 {}

/// The control characters that text holds are tab, form feed, and line breaks.
fn is_special(c: u16) -> bool {
    c < 32 && c != 9 && c != 12
}

struct Breaks<'a> {
    how: &'a How,
    line: u64,
    cr: bool,
    ended: bool,
    is_empty: bool,
    report: Report,
}

impl Breaks<'_> {
    fn end<U: Unit>(&mut self, kind: Break, out: &mut Vec<U>) {
        match kind {
            Break::Dos => self.report.dos += 1,
            Break::Unix => self.report.unix += 1,
            Break::Mac => self.report.mac += 1,
        }
        self.report.ended = Some(kind);
        let mut put = |text: &[u8]| out.extend(text.iter().map(|&b| U::from(b)));
        if kind == self.how.from {
            put(self.how.to.text());
            if self.how.double {
                put(self.how.to.text());
            }
        } else {
            put(kind.text());
        }
        let is_mac = Break::Mac == self.how.from || Break::Mac == self.how.to;
        self.ended = kind != Break::Mac || is_mac;
        if self.ended {
            self.line += 1;
        }
    }
    /// Convert the next piece. The bytes up to a symbol that ends it are done.
    fn push<U: Unit>(&mut self, mut text: &[U], out: &mut Vec<U>) -> Result<(), u16> {
        const STEP: usize = 32;
        while let Some(&first) = text.first() {
            let c: u16 = first.into();
            self.is_empty = false;
            if self.cr && c != 10 {
                self.cr = false;
                self.end(Break::Mac, out);
            }
            if is_special(c) {
                text = &text[1..];
                match c {
                    10 => {
                        let kind = if self.cr { Break::Dos } else { Break::Unix };
                        self.cr = false;
                        self.end(kind, out);
                        continue;
                    }
                    13 => {
                        self.cr = true;
                        continue;
                    }
                    _ => {
                        self.report.binary = true;
                        if !self.how.force {
                            return Err(c);
                        }
                        out.push(first);
                    }
                }
            } else {
                let is_special = |&c: &U| is_special(c.into());
                let mut run = 0;
                for step in text.chunks_exact(STEP) {
                    if step.iter().fold(false, |found, c| found | is_special(c)) {
                        break;
                    }
                    run += STEP;
                }
                let rest = &text[run..];
                run += rest.iter().position(is_special).unwrap_or(rest.len());
                let (plain, after) = text.split_at(run);
                out.extend_from_slice(plain);
                text = after;
            }
            self.ended = false;
            self.report.ended = None;
        }
        Ok(())
    }
    fn finish<U: Unit>(&mut self, out: &mut Vec<U>) {
        if std::mem::take(&mut self.cr) {
            self.end(Break::Mac, out);
        }
        self.report.is_open = !self.ended && !self.is_empty;
        if self.how.add_eol && self.report.is_open {
            out.extend(self.how.to.text().iter().map(|&b| U::from(b)));
            self.report.added = true;
        }
    }
}

/// UTF-16 bytes, with what one piece of input leaves for the next.
struct Wide {
    is_big: bool,
    odd: Option<u8>,
    high: Option<u16>,
    units: Vec<u16>,
}

impl Wide {
    fn units(&mut self, mut bytes: &[u8]) {
        let unit = if self.is_big {
            u16::from_be_bytes
        } else {
            u16::from_le_bytes
        };
        self.units.clear();
        self.units.extend(self.high.take());
        if let Some(odd) = self.odd.take() {
            let Some((&next, rest)) = bytes.split_first() else {
                self.odd = Some(odd);
                return;
            };
            self.units.push(unit([odd, next]));
            bytes = rest;
        }
        let (pairs, odd) = bytes.as_chunks::<2>();
        self.units.extend(pairs.iter().map(|&pair| unit(pair)));
        self.odd = odd.first().copied();
    }
    /// The units as UTF-8, up to one that is not text.
    fn text(&mut self, is_last: bool, out: &mut Vec<u8>) -> Result<(), &'static str> {
        let ends_high = |units: &[u16]| matches!(units.last(), Some(0xd800..=0xdbff));
        if !is_last && ends_high(&self.units) {
            self.high = self.units.pop();
        }
        let mut utf8 = [0; 4];
        for c in char::decode_utf16(self.units.iter().copied()) {
            let c = c.map_err(|e| match e.unpaired_surrogate() {
                0xd800..=0xdbff => MISSING_LOW,
                _ => MISSING_HIGH,
            })?;
            out.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
        }
        if is_last && self.odd.is_some() {
            return Err(CUT);
        }
        Ok(())
    }
    fn bytes(&self, units: &[u16], out: &mut Vec<u8>) {
        let bytes = if self.is_big {
            u16::to_be_bytes
        } else {
            u16::to_le_bytes
        };
        out.extend(units.iter().flat_map(|&unit| bytes(unit)));
    }
}

fn read_some(input: &mut impl Read, buffer: &mut [u8]) -> Result<usize, Stop> {
    loop {
        match input.read(buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            result => return result.map_err(Stop::Read),
        }
    }
}

/// Convert all of `input`. What the report says is so up to the end or the stop.
pub(crate) fn convert(
    how: &How,
    mut input: impl Read,
    out: &mut (impl Write + ?Sized),
) -> (Report, Result<(), Stop>) {
    let mut breaks = Breaks {
        how,
        line: 1,
        cr: false,
        ended: true,
        is_empty: true,
        report: Report::default(),
    };
    let result = stream(&mut breaks, &mut input, out);
    (breaks.report, result)
}

fn stream(
    breaks: &mut Breaks,
    input: &mut impl Read,
    out: &mut (impl Write + ?Sized),
) -> Result<(), Stop> {
    let how = breaks.how;
    let mut buffer = vec![0; 128 * 1024];
    let mut have = 0;
    let mark = loop {
        let start = &buffer[..have];
        let is_whole = |e: &Encoding| start.starts_with(e.mark());
        if let Some(found) = Encoding::MARKED.into_iter().find(is_whole) {
            break Some(found);
        }
        let may_be = |e: &Encoding| e.mark().starts_with(start);
        if !Encoding::MARKED.iter().any(may_be) {
            break None;
        }
        match read_some(input, &mut buffer[have..])? {
            0 => break None,
            more => have += more,
        }
    };
    let wide = mark.or(how.assume).filter(|e| e.is_wide());
    breaks.report.mark = mark;
    breaks.report.wide = wide;
    let mut converted = Vec::with_capacity(buffer.len() * 2);
    let is_marked = mark.is_some() || (wide.is_some() && how.keep_wide);
    if how.add_mark || (how.keep_mark && is_marked) {
        let written = match (mark, wide) {
            (_, Some(wide)) if how.keep_wide => wide,
            (Some(Encoding::Gb18030), _) => Encoding::Gb18030,
            _ => Encoding::Utf8,
        };
        breaks.report.wrote = Some(written);
        converted.extend_from_slice(written.mark());
    }
    // The characters of a text of Unicode are not those of a code page.
    let high = if mark.is_some() || wide.is_some() {
        None
    } else {
        how.high.table(how.from == Break::Unix)
    };
    let mut utf16 = Wide {
        is_big: wide == Some(Encoding::Utf16Be),
        odd: None,
        high: None,
        units: Vec::new(),
    };
    let (mut units, mut utf8) = (Vec::new(), Vec::new());
    let mut start = mark.map_or(0, |e| e.mark().len());
    loop {
        if start == have {
            start = 0;
            have = read_some(input, &mut buffer)?;
        }
        let is_last = have == 0;
        let piece = &mut buffer[start..have];
        start = have;
        let binary;
        let mut bad = None;
        if wide.is_none() {
            if let Some(high) = &high {
                piece.iter_mut().for_each(|b| *b = high[usize::from(*b)]);
            }
            binary = breaks.push(piece, &mut converted);
        } else if how.keep_wide {
            utf16.units(piece);
            units.clear();
            binary = breaks.push(&utf16.units, &mut units);
            if is_last {
                breaks.finish(&mut units);
            }
            utf16.bytes(&units, &mut converted);
            if is_last {
                converted.extend(utf16.odd);
            }
        } else {
            utf16.units(piece);
            utf8.clear();
            bad = utf16.text(is_last, &mut utf8).err();
            binary = breaks.push(&utf8, &mut converted);
        }
        if is_last && bad.is_none() && !(wide.is_some() && how.keep_wide) {
            breaks.finish(&mut converted);
        }
        out.write_all(&converted).map_err(Stop::Write)?;
        converted.clear();
        if let Err(symbol) = binary {
            return Err(Stop::Binary {
                symbol,
                wide: wide.is_some(),
                line: breaks.line,
            });
        }
        if let Some(reason) = bad {
            return Err(Stop::Wide(reason, breaks.line));
        }
        if is_last {
            return out.flush().map_err(Stop::Write);
        }
    }
}
