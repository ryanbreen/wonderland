//! Converts the most of a text by tables that are filled as its characters come up. What
//! needs more than one step is left to the caller: bytes that are no character, a character
//! that the target lacks, and the codes of four bytes.
use bu_locale::charset::{Charset, Decoder, Encoder};
use locale::translit::Translit;
use std::rc::Rc;

/// A cell that is still to be filled.
const NEW: u32 = 0;
/// The caller has to see to this.
const HARD: u32 = 1 << 31;
/// The target has no such character.
const ABSENT: u32 = HARD | 1;
/// Something else is written than the character.
const REPLACED: u32 = 1 << 30;

/// How the characters are read.
#[derive(Clone, Copy)]
enum Source {
    /// Each byte is one, and its cell has what is written for it.
    Bytes,
    /// Some have one byte and others two.
    Double,
    Utf8,
    /// Whether the high byte is the first one.
    Utf16(bool),
    Utf32(bool),
}

/// How the characters are written.
#[derive(Clone, Copy)]
enum Target {
    /// By a cell for each, with the bytes, and how many they are in the highest byte.
    Table,
    Utf8,
    Utf16(bool),
    Utf32(bool),
}

/// How many bytes are read before the output grows again.
const WINDOW: usize = 4096;

pub struct Bulk {
    from: Decoder,
    to: Encoder,
    translit: Option<Rc<Translit>>,
    source: Source,
    target: Target,
    /// The bytes of ASCII stay as they are.
    is_ascii_same: bool,
    is_same: bool,
    /// For each byte, the character. For Source::Bytes, what is written for it.
    single: [u32; 256],
    /// For each pair of bytes, the character.
    double: Vec<u32>,
    /// For each character of 16 bits, what is written for it.
    cells: Vec<u32>,
}

impl Bulk {
    /// None for the sets in which a character depends on those before or after it.
    pub fn new(from: &Decoder, to: &Encoder, translit: Option<&Rc<Translit>>) -> Option<Self> {
        if !from.is_plain() || !to.is_plain() {
            return None;
        }
        let source = match from.charset {
            Charset::Utf8 => Source::Utf8,
            Charset::Utf16(big) | Charset::Ucs2(big) => Source::Utf16(big),
            Charset::Utf32(big) => Source::Utf32(big),
            Charset::EastAsian(_) | Charset::Johab => Source::Double,
            _ => Source::Bytes,
        };
        let target = match to.charset {
            Charset::Utf8 => Target::Utf8,
            Charset::Utf16(big) => Target::Utf16(big),
            Charset::Utf32(big) => Target::Utf32(big),
            _ => Target::Table,
        };
        let mut bulk = Self {
            from: from.clone(),
            to: to.clone(),
            translit: translit.cloned(),
            source,
            target,
            is_ascii_same: false,
            is_same: matches!((source, target), (Source::Utf8, Target::Utf8)),
            single: [NEW; 256],
            double: match source {
                Source::Double => vec![NEW; 1 << 16],
                _ => Vec::new(),
            },
            cells: match target {
                Target::Table => vec![NEW; 1 << 16],
                _ => Vec::new(),
            },
        };
        bulk.is_ascii_same = (0..128).all(|byte| {
            let c = bulk.from.next(&[byte]);
            c == Ok((Some(char::from(byte)), 1)) && bulk.fill(byte.into()) == cell(&[byte])
        });
        Some(bulk)
    }

    /// Write what the start of the input stands for, and say how many bytes that was.
    /// With `drop` it passes over what the target lacks.
    pub fn run(&mut self, input: &[u8], out: &mut Vec<u8>, drop: bool, seen: &mut Seen) -> usize {
        if self.is_same {
            let valid = match std::str::from_utf8(input) {
                Ok(_) => input.len(),
                Err(e) => e.valid_up_to(),
            };
            out.extend(&input[..valid]);
            return valid;
        }
        let mut read = 0;
        while read < input.len() {
            // Room is made for a window at a time, as this can stop at each character.
            // No byte stands for more than four, and the last step can pass the end.
            let end = input.len().min(read + WINDOW);
            let start = out.len();
            out.resize(start + 4 * (end - read) + 64, 0);
            let mut step = Step {
                input,
                end,
                out: &mut out[start..],
                read,
                written: 0,
                drop,
                seen,
            };
            self.window(&mut step);
            let written = step.written;
            read = step.read;
            out.truncate(start + written);
            if read < end {
                break;
            }
        }
        read
    }

    fn window(&mut self, step: &mut Step) {
        match self.source {
            Source::Bytes => self.bytes(step),
            Source::Double => self.write(step, |bulk, input| bulk.double(input)),
            Source::Utf8 => self.write(step, |_, input| utf8(input)),
            Source::Utf16(big) => self.write(step, |_, input| {
                let unit = *input.first_chunk()?;
                let unit = match big {
                    true => u16::from_be_bytes(unit),
                    false => u16::from_le_bytes(unit),
                };
                (!(0xd800..0xe000).contains(&unit)).then_some((unit.into(), 2))
            }),
            Source::Utf32(big) => self.write(step, |_, input| {
                let unit = *input.first_chunk()?;
                let unit = match big {
                    true => u32::from_be_bytes(unit),
                    false => u32::from_le_bytes(unit),
                };
                char::from_u32(unit).map(|c| (c.into(), 4))
            }),
        }
    }

    fn bytes(&mut self, step: &mut Step) {
        while let Some(byte) = step.next() {
            if self.is_ascii_same && byte < 128 && step.ascii() {
                continue;
            }
            let at = usize::from(byte);
            if self.single[at] == NEW {
                self.single[at] = match self.from.next(&[byte]) {
                    Ok((Some(c), 1)) => self.fill(c.into()),
                    _ => HARD,
                };
            }
            if !step.put(self.single[at], 1) {
                return;
            }
        }
    }

    fn write(&mut self, step: &mut Step, next: impl Fn(&mut Self, &[u8]) -> Option<(u32, usize)>) {
        match self.target {
            Target::Table => self.each(step, next, |bulk, c| match bulk.cells.get(c as usize) {
                Some(&NEW) => {
                    let cell = bulk.fill(c);
                    bulk.cells[c as usize] = cell;
                    cell
                }
                Some(&cell) => cell,
                None => HARD,
            }),
            Target::Utf8 => self.each(step, next, |_, c| match c {
                0..0x80 => 1 << 24 | c,
                0x80..0x800 => 2 << 24 | (0x80 | c & 0x3f) << 8 | 0xc0 | c >> 6,
                0x800..0x10000 => {
                    let last = (0x80 | c & 0x3f) << 16;
                    3 << 24 | last | (0x80 | c >> 6 & 0x3f) << 8 | 0xe0 | c >> 12
                }
                _ => HARD,
            }),
            Target::Utf16(big) => self.each(step, next, |_, c| match u16::try_from(c) {
                Ok(unit) if big => 2 << 24 | u32::from(unit.swap_bytes()),
                Ok(unit) => 2 << 24 | u32::from(unit),
                Err(_) => HARD,
            }),
            Target::Utf32(big) => {
                while step.next().is_some() {
                    let Some((c, length)) = next(self, &step.input[step.read..]) else {
                        return;
                    };
                    let bytes = if big {
                        c.to_be_bytes()
                    } else {
                        c.to_le_bytes()
                    };
                    step.out[step.written..][..4].copy_from_slice(&bytes);
                    step.written += 4;
                    step.read += length;
                }
            }
        }
    }

    fn each(
        &mut self,
        step: &mut Step,
        next: impl Fn(&mut Self, &[u8]) -> Option<(u32, usize)>,
        cell: impl Fn(&mut Self, u32) -> u32,
    ) {
        while let Some(byte) = step.next() {
            if self.is_ascii_same && byte < 128 && step.ascii() {
                continue;
            }
            let Some((c, length)) = next(self, &step.input[step.read..]) else {
                return;
            };
            if !step.put(cell(self, c), length) {
                return;
            }
        }
    }

    /// A character of one byte or two.
    fn double(&mut self, input: &[u8]) -> Option<(u32, usize)> {
        let mut read = |bytes: &[u8]| match self.from.next(bytes) {
            Ok((Some(c), length)) if length == bytes.len() => u32::from(c) + 1,
            _ => HARD,
        };
        let first = *input.first()?;
        let cell = &mut self.single[usize::from(first)];
        if *cell == NEW {
            *cell = read(&[first]);
        }
        if *cell != HARD {
            return Some((*cell - 1, 1));
        }
        let pair = *input.first_chunk()?;
        let cell = &mut self.double[usize::from(u16::from_be_bytes(pair))];
        if *cell == NEW {
            *cell = read(&pair);
        }
        (*cell != HARD).then(|| (*cell - 1, 2))
    }

    /// The cell of a character.
    fn fill(&mut self, c: u32) -> u32 {
        let mut bytes = Vec::new();
        let c = char::from_u32(c).unwrap_or_default();
        if self.to.push(c, &mut bytes) {
            return cell(&bytes);
        }
        let Some(translit) = &self.translit else {
            return ABSENT;
        };
        let is_written =
            translit.is_alone(c) && translit.replace(&[c], &mut self.to, &mut bytes).is_some();
        match is_written && !bytes.is_empty() {
            true => REPLACED | cell(&bytes),
            false => HARD,
        }
    }
}

fn cell(bytes: &[u8]) -> u32 {
    let mut cell = [0; 4];
    match cell[..3].get_mut(..bytes.len()) {
        Some(space) => space.copy_from_slice(bytes),
        None => return HARD,
    }
    cell[3] = bytes.len() as u8;
    u32::from_le_bytes(cell)
}

/// The first character of a text that is short of four bytes in UTF-8.
fn utf8(input: &[u8]) -> Option<(u32, usize)> {
    let first = u32::from(*input.first()?);
    let next = |at: usize| match input.get(at) {
        Some(&byte) if byte & 0xc0 == 0x80 => Some(u32::from(byte & 0x3f)),
        _ => None,
    };
    match first {
        0..0x80 => Some((first, 1)),
        0xc2..0xe0 => Some(((first & 0x1f) << 6 | next(1)?, 2)),
        0xe0..0xf0 => {
            let c = (first & 0xf) << 12 | next(1)? << 6 | next(2)?;
            (c >= 0x800 && !(0xd800..0xe000).contains(&c)).then_some((c, 3))
        }
        _ => None,
    }
}

/// What a run did to characters that the target lacks.
#[derive(Default)]
pub struct Seen {
    pub dropped: bool,
    pub replaced: bool,
}

/// How far one run has come.
struct Step<'a> {
    input: &'a [u8],
    /// Where no more characters begin.
    end: usize,
    out: &'a mut [u8],
    read: usize,
    written: usize,
    drop: bool,
    seen: &'a mut Seen,
}

impl Step<'_> {
    #[inline]
    fn next(&self) -> Option<u8> {
        self.input[..self.end].get(self.read).copied()
    }

    /// Copy sixteen bytes of ASCII, if those are the next.
    #[inline]
    fn ascii(&mut self) -> bool {
        match self.input[self.read..].first_chunk::<16>() {
            Some(chunk) if chunk.is_ascii() => {
                self.out[self.written..][..16].copy_from_slice(chunk);
                self.read += 16;
                self.written += 16;
                true
            }
            _ => false,
        }
    }

    #[inline]
    fn put(&mut self, cell: u32, length: usize) -> bool {
        if cell & HARD != 0 {
            if cell != ABSENT || !self.drop {
                return false;
            }
            self.seen.dropped = true;
        } else {
            self.out[self.written..][..4].copy_from_slice(&cell.to_le_bytes());
            self.written += (cell >> 24 & 3) as usize;
            self.seen.replaced |= cell & REPLACED != 0;
        }
        self.read += length;
        true
    }
}
