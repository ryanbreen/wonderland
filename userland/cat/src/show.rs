//! Text with what the options show in it: numbers, ends of lines, and control bytes.
use std::io::{self, Write};

/// How much text is changed at a time.
const PIECE: usize = 1024;
/// The most that comes out of a byte: the number of its line and its four characters.
const MOST: usize = 32;
/// How many bytes are looked at together.
const WIDE: usize = 32;
/// How much is gathered before it is written.
const FULL: usize = 1 << 16;

/// The number of a line, before a tab, in the column where it stands.
struct Number {
    /// The columns, and room to copy as many again from the last of them on.
    text: [u8; 2 * Number::WIDTH],
    from: usize,
}

impl Number {
    const WIDTH: usize = 21;

    fn new() -> Self {
        let mut text = [b' '; 2 * Self::WIDTH];
        text[Self::WIDTH - 2] = b'0';
        text[Self::WIDTH - 1] = b'\t';
        Self {
            text,
            from: Self::WIDTH - 7,
        }
    }

    /// Go on to the next number. Its text is the first of what this returns, with its length.
    fn next(&mut self) -> (&[u8], usize) {
        for (at, digit) in self.text[..Self::WIDTH - 1].iter_mut().enumerate().rev() {
            match *digit {
                b'9' => *digit = b'0',
                b' ' => {
                    *digit = b'1';
                    self.from = self.from.min(at);
                    break;
                }
                _ => {
                    *digit += 1;
                    break;
                }
            }
        }
        (&self.text[self.from..], Self::WIDTH - self.from)
    }
}

pub struct Show {
    pub number: bool,
    pub nonblank: bool,
    pub squeeze: bool,
    pub visible: bool,
    pub ends: bool,
    pub tabs: bool,
}

pub struct Shown {
    how: Show,
    /// What each byte becomes, and how much of that counts.
    table: [([u8; 4], u8); 256],
    /// A carriage return shows only before the end of a line.
    waits: bool,
    number: Number,
    /// The next byte starts a line, the line before it was empty, and a carriage return
    /// waits for the byte that follows it.
    start: bool,
    blank: bool,
    cr: bool,
    made: Vec<u8>,
    at: usize,
}

/// The bytes, each of them 0 or 1, as the bits of a number, with the first one lowest.
fn bits(bytes: &[u8; WIDE]) -> u32 {
    // The highest byte of the product has a bit from each byte.
    const GATHER: u64 = 0x0102_0408_1020_4080;
    let words = bytes.as_chunks::<8>().0.iter().rev();
    words.fold(0, |bits, word| {
        bits << 8 | (u64::from_le_bytes(*word).wrapping_mul(GATHER) >> 56) as u32
    })
}

impl Shown {
    pub fn new(how: Show) -> Self {
        let table = std::array::from_fn(|b| {
            let b = b as u8;
            let mut text = [b, 0, 0, 0];
            let mut len = 1;
            if b == b'\n' {
                if how.ends {
                    (text, len) = (*b"$\n\0\0", 2);
                }
            } else if b == b'\t' {
                if how.tabs {
                    (text, len) = (*b"^I\0\0", 2);
                }
            } else if how.visible {
                let low = b & 127;
                let (first, second) = match low {
                    0..=31 => (b'^', low + 64),
                    127 => (b'^', b'?'),
                    _ => (low, 0),
                };
                len = 1 + u8::from(second != 0);
                text = [first, second, 0, 0];
                if b >= 128 {
                    text = [b'M', b'-', first, second];
                    len += 2;
                }
            }
            (text, len)
        });
        Self {
            waits: how.ends && !how.visible,
            how,
            table,
            number: Number::new(),
            start: true,
            blank: false,
            cr: false,
            made: vec![0; FULL + PIECE * MOST],
            at: 0,
        }
    }

    /// Put what a byte becomes at `at`. Return where that ends.
    #[inline(always)]
    fn put(&mut self, at: usize, b: u8) -> usize {
        let (shown, len) = &self.table[usize::from(b)];
        self.made[at..at + 4].copy_from_slice(shown);
        at + usize::from(*len)
    }

    /// Start a line at `at`, which is empty or not. Return where its text goes, or nothing for
    /// an empty line that is left out.
    #[inline(always)]
    fn line(&mut self, at: usize, blank: bool) -> Option<usize> {
        if blank && self.how.squeeze && self.blank {
            return None;
        }
        self.start = false;
        self.blank = blank;
        if !self.how.number || self.how.nonblank && blank {
            return Some(at);
        }
        let (number, len) = self.number.next();
        self.made[at..at + Number::WIDTH].copy_from_slice(&number[..Number::WIDTH]);
        Some(at + len)
    }

    /// Put a piece of the text. `LINES` says whether something happens where a line starts.
    fn text<const LINES: bool>(&mut self, text: &[u8]) {
        let Show {
            visible,
            ends,
            tabs,
            ..
        } = self.how;
        let (waits, ends) = (self.waits, ends | LINES);
        // A one for each byte that may change. Without a branch, a processor looks at many
        // at once.
        let changes = |b: u8| {
            let other = (b.wrapping_sub(b' ') >= 95) & (b != b'\n') & (b != b'\t');
            let known = (b == b'\n') & ends | (b == b'\t') & tabs | (b == b'\r') & waits;
            u8::from(other & visible | known)
        };
        let returned = |next: Option<&u8>| {
            if next == Some(&b'\n') {
                *b"^M"
            } else {
                *b"\r\0"
            }
        };
        let mut at = self.at;
        if std::mem::take(&mut self.cr) {
            let shown = returned(text.first());
            self.made[at..at + 2].copy_from_slice(&shown);
            at += 1 + usize::from(shown[1] != 0);
        }
        let mut last = [0; 2 * WIDE];
        let mut start = 0;
        while start < text.len() {
            let bytes = text[start..].first_chunk().unwrap_or_else(|| {
                last[..text.len() - start].copy_from_slice(&text[start..]);
                &last
            });
            let count = WIDE.min(text.len() - start);
            start += count;
            let mut found = [0; WIDE];
            for (found, &b) in found.iter_mut().zip(bytes) {
                *found = changes(b)
            }
            let mut found = bits(&found) & (u32::MAX >> (WIDE - count));
            if visible && !LINES && found.count_ones() > WIDE as u32 / 4 {
                for &b in &bytes[..count] {
                    at = self.put(at, b)
                }
                continue;
            }
            // What stays the same is copied with what follows it, so that every copy has the
            // same length and takes no call.
            let mut from = 0;
            while found != 0 {
                let next = found.trailing_zeros() as usize;
                found &= found - 1;
                let b = bytes[next];
                if LINES && self.start {
                    let Some(line) = self.line(at, b == b'\n' && next == from) else {
                        from = next + 1;
                        continue;
                    };
                    at = line
                }
                self.made[at..at + WIDE].copy_from_slice(&bytes[from..from + WIDE]);
                at += next - from;
                from = next + 1;
                if waits && b == b'\r' {
                    let after = text.get(start - count + from);
                    self.cr = after.is_none();
                    if !self.cr {
                        let shown = returned(after);
                        self.made[at..at + 2].copy_from_slice(&shown);
                        at += 1 + usize::from(shown[1] != 0);
                    }
                    continue;
                }
                at = self.put(at, b);
                if LINES {
                    self.start = b == b'\n'
                }
            }
            if from == count {
                continue;
            }
            if LINES && self.start {
                at = self.line(at, false).unwrap_or(at)
            }
            self.made[at..at + WIDE].copy_from_slice(&bytes[from..from + WIDE]);
            at += count - from;
        }
        self.at = at;
    }

    pub fn show(&mut self, text: &[u8], out: &mut impl Write) -> io::Result<()> {
        for piece in text.chunks(PIECE) {
            if self.how.number || self.how.squeeze {
                self.text::<true>(piece);
            } else {
                self.text::<false>(piece);
            }
            if self.at >= FULL {
                self.write(out)?;
            }
        }
        self.write(out)
    }

    fn write(&mut self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(&self.made[..std::mem::take(&mut self.at)])
    }

    /// Put what waits when no more text comes.
    pub fn end(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.cr {
            out.write_all(b"\r")?
        }
        Ok(())
    }
}

/// Many bytes are looked at together. This does the same with one after the other.
#[test]
fn each_byte_is_shown_as_it_is_alone() {
    // Lines of each length up to some blocks, plain ones and others, and every byte.
    let mut text: Vec<u8> = (0..=255).collect();
    for len in 0..100 {
        text.extend((0..len).map(|i| if i % 37 == 5 { 150 + i } else { b'a' + i % 26 }));
        text.extend(if len % 9 == 4 { "\t\r\n" } else { "\n" }.bytes());
    }
    for visible in [false, true] {
        for ends in [false, true] {
            for (tabs, number) in [(false, false), (true, false), (false, true), (true, true)] {
                let mut lines = 0;
                let mut expected = Vec::new();
                for line in text.split_inclusive(|&b| b == b'\n') {
                    lines += 1;
                    if number {
                        expected.extend(format!("{lines:6}\t").bytes());
                    }
                    for (at, &b) in line.iter().enumerate() {
                        let low = b & 127;
                        match b {
                            b'\n' if ends => expected.extend(b"$\n"),
                            b'\t' if tabs => expected.extend(b"^I"),
                            b'\r' if ends && line[at + 1..] == *b"\n" => expected.extend(b"^M"),
                            b'\n' | b'\t' => expected.push(b),
                            _ if visible => {
                                expected.extend(if b < 128 { "" } else { "M-" }.bytes());
                                match low {
                                    0..=31 | 127 => expected.extend([b'^', low ^ 64]),
                                    _ => expected.push(low),
                                }
                            }
                            _ => expected.push(b),
                        }
                    }
                }
                let mut out = Vec::new();
                let mut shown = Shown::new(Show {
                    number,
                    nonblank: false,
                    squeeze: false,
                    visible,
                    ends,
                    tabs,
                });
                shown.show(&text, &mut out).unwrap();
                shown.end(&mut out).unwrap();
                assert!(out == expected, "{visible} {ends} {tabs} {number}");
            }
        }
    }
}
