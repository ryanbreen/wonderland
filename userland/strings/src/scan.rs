//! Finding the strings, in one pass over buffers of the input.
use std::io::{self, Read, Write};

const SIZE: usize = 64 << 10;

/// What a character of the input is made of.
#[derive(Clone, Copy, PartialEq)]
pub enum Unit {
    Byte,
    /// This many bytes, 2 or 4. The least significant one is the first if `little`.
    Wide {
        width: usize,
        little: bool,
    },
    /// UTF-8, and how to show what is not ASCII.
    Unicode(Unicode),
}
#[derive(Clone, Copy, PartialEq)]
pub enum Unicode {
    Locale,
    Hex,
    Escape,
    /// As escapes, which are red on a terminal.
    Highlight(bool),
}

pub struct Search<'a> {
    /// The fewest characters of a string, at least one.
    pub min: usize,
    pub radix: Option<u8>,
    pub unit: Unit,
    pub filename: bool,
    pub end: &'a [u8],
    /// Which bytes a string can hold.
    pub graphic: [bool; 256],
}

/// A string that a buffer ended in.
#[derive(Default)]
struct Run {
    /// Its first byte that was not written yet, in the buffer.
    from: usize,
    chars: usize,
    /// It is long enough, and its beginning was written.
    shown: bool,
}

impl Search<'_> {
    /// Search a part of `name` that starts at `base`.
    pub fn scan(
        &self,
        mut reader: impl Read,
        mut base: u64,
        name: &[u8],
        out: &mut impl Write,
    ) -> io::Result<()> {
        let mut buf = vec![0; SIZE];
        let mut len = 0;
        let mut run = Run::default();
        let mut at = 0;
        loop {
            if len == buf.len() {
                // A string is as long as the buffer, and not long enough to show.
                buf.resize(2 * len, 0);
            }
            let more = loop {
                match reader.read(&mut buf[len..]) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    result => break result?,
                }
            };
            len += more;
            let end = more == 0;
            let data = &buf[..len];
            at = match self.unit {
                Unit::Byte => self.bytes(data, at, &mut run, base, name, out)?,
                _ => self.units(data, end, at, &mut run, base, name, out)?,
            };
            if end {
                if run.shown {
                    out.write_all(self.end)?;
                }
                return Ok(());
            }
            let kept = if run.chars > 0 { run.from } else { at };
            buf.copy_within(kept..len, 0);
            len -= kept;
            at -= kept;
            run.from = 0;
            base += kept as u64;
        }
    }

    fn prefix(&self, place: u64, name: &[u8], out: &mut impl Write) -> io::Result<()> {
        if self.filename {
            out.write_all(name)?;
            out.write_all(b": ")?;
        }
        match self.radix {
            Some(b'o') => write!(out, "{place:7o} "),
            Some(b'x') => write!(out, "{place:7x} "),
            Some(_) => write!(out, "{place:7} "),
            None => Ok(()),
        }
    }

    /// Where the first string that is long enough starts, or one that reaches the end.
    fn find(&self, data: &[u8], mut start: usize) -> usize {
        loop {
            let window = match start.checked_add(self.min) {
                Some(end) if end <= data.len() => &data[start..end],
                _ => &data[start..],
            };
            // From the back, because a byte that ends a string there rules out the most.
            match window.iter().rposition(|&b| !self.graphic[b as usize]) {
                Some(at) => start += at + 1,
                None => return start,
            }
        }
    }

    fn bytes(
        &self,
        data: &[u8],
        mut at: usize,
        run: &mut Run,
        base: u64,
        name: &[u8],
        out: &mut impl Write,
    ) -> io::Result<usize> {
        loop {
            if !run.shown {
                run.from = self.find(data, if run.chars > 0 { run.from } else { at });
                run.chars = data.len() - run.from;
                if run.chars < self.min {
                    return Ok(data.len());
                }
                self.prefix(base + run.from as u64, name, out)?;
                run.shown = true;
                at = run.from + self.min;
            }
            let rest = &data[at..];
            let stop = rest.iter().position(|&b| !self.graphic[b as usize]);
            at += stop.unwrap_or(rest.len());
            out.write_all(&data[run.from..at])?;
            if stop.is_none() {
                // The next buffer starts here.
                (run.chars, run.from) = (0, at);
                return Ok(at);
            }
            out.write_all(self.end)?;
            *run = Run::default();
        }
    }

    /// The length of the character at the start of `data`, if a string can hold it.
    fn char(&self, data: &[u8]) -> Option<usize> {
        let byte = *data.first()?;
        let Unit::Wide { width, little } = self.unit else {
            if byte < 0x80 {
                return self.graphic[byte as usize].then_some(1);
            }
            // The well-formed sequences, from table 3-7 of the Unicode Standard. The others
            // are longer than they need to be, surrogates, or above U+10FFFF.
            let len = match (byte, *data.get(1)?) {
                (0xc2..=0xdf, 0x80..=0xbf) => 2,
                (0xe0, 0xa0..=0xbf)
                | (0xe1..=0xec | 0xee..=0xef, 0x80..=0xbf)
                | (0xed, 0x80..=0x9f) => 3,
                (0xf0, 0x90..=0xbf) | (0xf1..=0xf3, 0x80..=0xbf) | (0xf4, 0x80..=0x8f) => 4,
                _ => return None,
            };
            let rest = data.get(2..len)?;
            return rest.iter().all(|b| b & 0xc0 == 0x80).then_some(len);
        };
        let code = match (width, little) {
            (2, true) => u16::from_le_bytes(*data.first_chunk()?).into(),
            (2, false) => u16::from_be_bytes(*data.first_chunk()?).into(),
            (_, true) => u32::from_le_bytes(*data.first_chunk()?),
            (_, false) => u32::from_be_bytes(*data.first_chunk()?),
        };
        (code < 0x80 && self.graphic[code as usize]).then_some(width)
    }

    #[allow(clippy::too_many_arguments)]
    fn units(
        &self,
        data: &[u8],
        end: bool,
        mut at: usize,
        run: &mut Run,
        base: u64,
        name: &[u8],
        out: &mut impl Write,
    ) -> io::Result<usize> {
        // The bytes of one character, less one, can be the start of one.
        let limit = data.len().saturating_sub(if end { 0 } else { 3 });
        while at < limit {
            let Some(len) = self.char(&data[at..]) else {
                if run.shown {
                    self.write(&data[run.from..at], out)?;
                    out.write_all(self.end)?;
                }
                *run = Run::default();
                // A character can start inside what was none.
                at += 1;
                continue;
            };
            if run.chars == 0 && !run.shown {
                run.from = at;
            }
            at += len;
            run.chars += 1;
            if run.chars == self.min && !run.shown {
                self.prefix(base + run.from as u64, name, out)?;
                run.shown = true;
            }
        }
        if run.shown {
            self.write(&data[run.from..at], out)?;
            (run.chars, run.from) = (0, at);
        }
        Ok(at)
    }

    fn write(&self, mut data: &[u8], out: &mut impl Write) -> io::Result<()> {
        while let Some(len) = self.char(data) {
            let (char, rest) = data.split_at(len);
            data = rest;
            let how = match self.unit {
                Unit::Unicode(how) if len > 1 => how,
                Unit::Wide { little: false, .. } => {
                    out.write_all(&char[len - 1..])?;
                    continue;
                }
                _ => {
                    out.write_all(&char[..1])?;
                    continue;
                }
            };
            match how {
                Unicode::Locale => out.write_all(char)?,
                Unicode::Hex => {
                    out.write_all(b"<0x")?;
                    char.iter().try_for_each(|b| write!(out, "{b:02x}"))?;
                    out.write_all(b">")?;
                }
                Unicode::Escape | Unicode::Highlight(_) => {
                    let first = u32::from(char[0]) & (0x7f >> len);
                    let code = char[1..].iter();
                    let code = code.fold(first, |n, &b| n << 6 | u32::from(b & 0x3f));
                    let width = if len == 4 { 6 } else { 4 };
                    if how == Unicode::Highlight(true) {
                        write!(out, "\x1b[31;47m\\u{code:0width$x}\x1b[0m")?;
                    } else {
                        write!(out, "\\u{code:0width$x}")?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives its bytes in parts, as a pipe does.
    struct Parts<'a>(&'a [u8], usize);
    impl Read for Parts<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let len = self.1.min(self.0.len()).min(buf.len());
            buf[..len].copy_from_slice(&self.0[..len]);
            self.0 = &self.0[len..];
            Ok(len)
        }
    }

    #[test]
    fn a_character_is_well_formed() {
        let search = Search {
            min: 1,
            radix: None,
            unit: Unit::Unicode(Unicode::Escape),
            filename: false,
            end: b"",
            graphic: [true; 256],
        };
        for c in [
            '\u{80}', '\u{7ff}', '\u{800}', '\u{d7ff}', '\u{e000}', '\u{ffff}',
        ] {
            let text = c.to_string();
            assert_eq!(search.char(text.as_bytes()), Some(text.len()), "{c:?}");
        }
        for c in ['\u{10000}', '\u{10ffff}'] {
            assert_eq!(search.char(c.to_string().as_bytes()), Some(4), "{c:?}");
        }
        for bad in [
            &b"\xc0\x80"[..],
            b"\xc1\xbf",
            b"\xe0\x9f\xbf",
            b"\xed\xa0\x80",
            b"\xf0\x8f\xbf\xbf",
            b"\xf4\x90\x80\x80",
            b"\xf5\x80\x80\x80",
            b"\xe2\x82A",
        ] {
            assert_eq!(search.char(bad), None, "{bad:x?}");
        }
    }

    #[test]
    fn strings_that_cross_buffers_are_whole() {
        let mut data = vec![0; SIZE - 3];
        data.extend(b"crossing\0abc\0");
        data.resize(2 * SIZE - 2, 1);
        data.extend("é€wide".as_bytes());
        data.extend([0xc3, 0]);
        data.extend(vec![b'x'; 2 * SIZE]);
        let long = "x".repeat(2 * SIZE);
        for part in [usize::MAX, 4099, 61] {
            for (unit, middle) in [
                (Unit::Byte, format!("{:7} wide", 2 * SIZE + 3)),
                (
                    Unit::Unicode(Unicode::Locale),
                    format!("{:7} é€wide", 2 * SIZE - 2),
                ),
            ] {
                for min in [4, SIZE + 9] {
                    let search = Search {
                        min,
                        radix: Some(b'd'),
                        unit,
                        filename: false,
                        end: b"|",
                        graphic: std::array::from_fn(|n| (32..127).contains(&n)),
                    };
                    let mut out = Vec::new();
                    let parts = Parts(&data, part);
                    search.scan(parts, 0, b"", &mut out).unwrap();
                    let tail = format!("{:7} {long}|", data.len() - long.len());
                    let first = format!("{:7} crossing|{middle}|", SIZE - 3);
                    let want = if min == 4 { first + &tail } else { tail };
                    assert!(out == want.as_bytes(), "{part} {min}");
                }
            }
        }
    }
}
