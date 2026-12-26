//! Text with what the options show in it: numbers, ends of lines, and control bytes.
use bu_bytes::find_byte;
use std::io::{self, Write};

/// How much text is changed at a time.
const PIECE: usize = 1024;
/// The most that comes out of a byte: the number of its line and its four characters.
const MOST: usize = 32;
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
    /// What each byte becomes, and how much of that counts. Nothing if all stay as they are.
    table: Option<[([u8; 4], u8); 256]>,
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
        let changes = how.visible || how.ends || how.tabs;
        Self {
            waits: how.ends && !how.visible,
            how,
            table: changes.then_some(table),
            number: Number::new(),
            start: true,
            blank: false,
            cr: false,
            made: vec![0; FULL + PIECE * MOST],
            at: 0,
        }
    }

    fn put(&mut self, text: &[u8]) {
        self.put_first(text, text.len());
    }

    /// Put the first bytes of a text. A few of them are copied with what follows them, since a
    /// copy whose length is known takes no call. What is too much is written over.
    #[inline]
    fn put_first(&mut self, text: &[u8], len: usize) {
        const FEW: usize = 16;
        let made = &mut self.made[self.at..];
        match (made.first_chunk_mut::<FEW>(), text.first_chunk::<FEW>()) {
            (Some(made), Some(text)) if len <= FEW => *made = *text,
            _ => made[..len].copy_from_slice(&text[..len]),
        }
        self.at += len;
    }

    /// Put text that is not at the start of a line, or not where that matters.
    fn text(&mut self, mut text: &[u8]) {
        let Some(table) = &self.table else {
            return self.put(text);
        };
        if self.waits && (self.cr || text.contains(&b'\r')) {
            for &b in text {
                if std::mem::take(&mut self.cr) {
                    self.put(if b == b'\n' { b"^M" } else { b"\r" });
                }
                match b {
                    b'\r' => self.cr = true,
                    b'\n' => self.put(b"$\n"),
                    b'\t' if self.how.tabs => self.put(b"^I"),
                    _ => self.put(&[b]),
                }
            }
            return;
        }
        if self.waits && !self.how.tabs {
            while let Some(end) = find_byte(text, b'\n') {
                self.put_first(text, end);
                self.made[self.at..self.at + 2].copy_from_slice(b"$\n");
                self.at += 2;
                text = &text[end + 1..];
            }
            return self.put(text);
        }
        const ONES: u64 = u64::MAX / 255;
        const HIGH: u64 = ONES << 7;
        let mut at = self.at;
        while let Some(bytes) = text.first_chunk::<8>() {
            let word = u64::from_le_bytes(*bytes);
            // The high bit of each byte that is no printable character of ASCII. Only
            // such a one can change.
            let other = (!((word | HIGH) - ONES * 32) | ((word & !HIGH) + ONES) | word) & HIGH;
            if other.count_ones() > 2 {
                for b in bytes {
                    let (shown, len) = &table[usize::from(*b)];
                    self.made[at..at + 4].copy_from_slice(shown);
                    at += usize::from(*len);
                }
                text = &text[8..];
                continue;
            }
            self.made[at..at + 8].copy_from_slice(bytes);
            let same = other.trailing_zeros() as usize / 8;
            at += same;
            text = &text[same..];
            if same < 8 {
                let (shown, len) = &table[usize::from(text[0])];
                self.made[at..at + 4].copy_from_slice(shown);
                at += usize::from(*len);
                text = &text[1..];
            }
        }
        for &b in text {
            let (shown, len) = &table[usize::from(b)];
            self.made[at..at + 4].copy_from_slice(shown);
            at += usize::from(*len);
        }
        self.at = at;
    }

    fn lines(&mut self, mut text: &[u8]) {
        while let Some(&first) = text.first() {
            if self.start {
                let blank = first == b'\n';
                if blank && self.how.squeeze && self.blank {
                    text = &text[1..];
                    continue;
                }
                self.blank = blank;
                if self.how.number && !(self.how.nonblank && blank) {
                    let (number, len) = self.number.next();
                    let made = &mut self.made[self.at..self.at + Number::WIDTH];
                    made.copy_from_slice(&number[..Number::WIDTH]);
                    self.at += len;
                }
            }
            let end = find_byte(text, b'\n');
            self.start = end.is_some();
            let end = end.map_or(text.len(), |end| end + 1);
            if self.table.is_none() {
                self.put_first(text, end);
            } else {
                self.text(&text[..end]);
            }
            text = &text[end..];
        }
    }

    pub fn show(&mut self, text: &[u8], out: &mut impl Write) -> io::Result<()> {
        for piece in text.chunks(PIECE) {
            if self.how.number || self.how.squeeze {
                self.lines(piece);
            } else {
                self.text(piece);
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
