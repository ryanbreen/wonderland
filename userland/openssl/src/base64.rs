//! Base64 (RFC 4648 section 4) as `openssl enc` writes and reads it, piece by piece.
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// The bytes and the characters of a line.
const LINE: usize = 48;
const WIDTH: usize = 64;

/// Text with a line feed after each 64 characters, or in one line without any.
pub struct Encoder {
    /// What does not fill a line yet.
    rest: Vec<u8>,
    lines: bool,
}
fn put(out: &mut Vec<u8>, raw: &[u8]) {
    let letter = |n: u32| ALPHABET[(n & 63) as usize];
    let (whole, rest) = raw.as_chunks::<3>();
    for [a, b, c] in whole {
        let n = u32::from(*a) << 16 | u32::from(*b) << 8 | u32::from(*c);
        out.extend([letter(n >> 18), letter(n >> 12), letter(n >> 6), letter(n)]);
    }
    match rest {
        [a] => {
            let n = u32::from(*a) << 16;
            out.extend([letter(n >> 18), letter(n >> 12), b'=', b'=']);
        }
        [a, b] => {
            let n = u32::from(*a) << 16 | u32::from(*b) << 8;
            out.extend([letter(n >> 18), letter(n >> 12), letter(n >> 6), b'=']);
        }
        _ => {}
    }
}
/// The digits of whole groups. Each takes the same steps, many of them at once.
fn digits<const N: usize, const M: usize>(raw: &[u8; N]) -> [u8; M] {
    let mut out = [0; M];
    for (to, [a, b, c]) in out.as_chunks_mut::<4>().0.iter_mut().zip(raw.as_chunks().0) {
        *to = [
            a >> 2,
            (a << 4 | b >> 4) & 63,
            (b << 2 | c >> 6) & 63,
            c & 63,
        ];
    }
    for to in &mut out {
        let n: u8 = *to;
        let after = |last: u8, step: u8| if n > last { step } else { 0 };
        // From letter to letter, to the figures, to the plus sign, and to the slash.
        let more = after(25, 6).wrapping_sub(after(51, 75));
        let more = more.wrapping_sub(after(61, 15)).wrapping_add(after(62, 3));
        *to = n.wrapping_add(b'A').wrapping_add(more);
    }
    out
}
impl Encoder {
    pub fn new(lines: bool) -> Self {
        let rest = Vec::with_capacity(LINE);
        Self { rest, lines }
    }
    fn line(&self, out: &mut Vec<u8>, raw: &[u8]) {
        put(out, raw);
        if self.lines {
            out.push(b'\n');
        }
    }
    pub fn add(&mut self, mut raw: &[u8], out: &mut Vec<u8>) {
        out.reserve(raw.len().div_ceil(LINE) * (WIDTH + 1));
        if !self.rest.is_empty() {
            let (first, more) = raw.split_at(raw.len().min(LINE - self.rest.len()));
            self.rest.extend(first);
            raw = more;
            if self.rest.len() < LINE {
                return;
            }
            self.line(out, &self.rest);
            self.rest.clear();
        }
        let (lines, rest) = raw.as_chunks::<LINE>();
        for own in lines {
            let mut line = [b'\n'; WIDTH + 1];
            line[..WIDTH].copy_from_slice(&digits::<LINE, WIDTH>(own));
            out.extend(&line[..WIDTH + usize::from(self.lines)]);
        }
        self.rest.extend(rest);
    }
    pub fn end(&mut self, out: &mut Vec<u8>) {
        if !self.rest.is_empty() {
            self.line(out, &self.rest);
            self.rest.clear();
        }
    }
}

/// What a character stands for, or 255. Each takes the same steps, many of them at once.
fn values<const N: usize>(text: &[u8; N]) -> [u8; N] {
    text.map(|byte| {
        let from = |first: u8, count: u8, value: u8| {
            let own = byte.wrapping_sub(first);
            if own < count {
                own + value + 1
            } else {
                0
            }
        };
        let letter = from(b'A', 26, 0) | from(b'a', 26, 26);
        let other = from(b'0', 10, 52) | from(b'+', 1, 62) | from(b'/', 1, 63);
        (letter | other).wrapping_sub(1)
    })
}
/// The bytes of whole groups, unless something else is between them.
fn whole<const N: usize, const M: usize>(text: &[u8; N]) -> Option<[u8; M]> {
    let values = values(text);
    if values.iter().fold(0, |all, own| all | own) > 63 {
        return None;
    }
    let mut out = [0; M];
    for (to, [a, b, c, d]) in out
        .as_chunks_mut::<3>()
        .0
        .iter_mut()
        .zip(values.as_chunks().0)
    {
        *to = [a << 2 | b >> 4, b << 4 | c >> 2, c << 6 | d];
    }
    Some(out)
}

/// The other way. Space between the characters is passed over.
#[derive(Default)]
pub struct Decoder {
    bits: u32,
    count: usize,
    fill: usize,
}
impl Decoder {
    /// None once something is no Base64. What stands before it is in `out` all the same.
    pub fn add(&mut self, mut text: &[u8], out: &mut Vec<u8>) -> Option<()> {
        out.reserve(text.len() / 4 * 3 + 3);
        loop {
            if self.count == 0 {
                while let Some((line, rest)) = text.split_first_chunk::<WIDTH>() {
                    let Some(own) = whole::<WIDTH, LINE>(line) else {
                        break;
                    };
                    out.extend(own);
                    text = rest;
                }
            }
            let Some((byte, rest)) = text.split_first() else {
                break;
            };
            text = rest;
            let value = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b' ' | b'\t' | b'\r' | b'\n' => continue,
                b'=' if self.count >= 2 && self.count + self.fill < 4 => {
                    self.fill += 1;
                    if self.count + self.fill == 4 {
                        let own = (self.bits << (6 * self.fill)).to_be_bytes();
                        out.extend(&own[1..4 - self.fill]);
                    }
                    continue;
                }
                _ => return None,
            };
            // Nothing follows what fills up the end.
            if self.fill > 0 {
                return None;
            }
            self.bits = self.bits << 6 | u32::from(value);
            self.count += 1;
            if self.count == 4 {
                out.extend(&self.bits.to_be_bytes()[1..]);
                (self.bits, self.count) = (0, 0);
            }
        }
        Some(())
    }
    /// Whether the text ended where one can.
    pub fn end(&self) -> Option<()> {
        (self.count == 0 || self.count + self.fill == 4).then_some(())
    }
}

#[test]
fn pieces_make_the_same_text() {
    let raw: Vec<u8> = (0..=255).cycle().take(500).collect();
    for size in [1, 47, 48, 49, 200, 500] {
        for lines in [false, true] {
            let (mut own, mut text) = (Encoder::new(lines), Vec::new());
            raw.chunks(size).for_each(|part| own.add(part, &mut text));
            own.end(&mut text);
            let widest = text.split(|b| *b == b'\n').map(<[u8]>::len).max();
            assert_eq!(widest, Some(if lines { WIDTH } else { 668 }));
            let (mut own, mut back) = (Decoder::default(), Vec::new());
            for part in text.chunks(size) {
                own.add(part, &mut back).unwrap();
            }
            own.end().unwrap();
            assert_eq!(back, raw);
        }
    }
}
#[test]
fn text_that_is_broken() {
    for (text, want, good) in [
        ("aGVsbG8=", "hello", true),
        ("aG Vs\r\nbG8=\n", "hello", true),
        ("aGVs$", "hel", false),
        ("aGVsb", "hel", false),
        ("aGVsbG8", "hel", false),
        ("aGVsbG8=a", "hello", false),
        ("aGVsbG8==", "hello", false),
        ("====", "", false),
        ("", "", true),
    ] {
        let (mut own, mut out) = (Decoder::default(), Vec::new());
        let found = own.add(text.as_bytes(), &mut out).and_then(|()| own.end());
        assert_eq!(
            (&out[..], found.is_some()),
            (want.as_bytes(), good),
            "{text}"
        );
    }
}
