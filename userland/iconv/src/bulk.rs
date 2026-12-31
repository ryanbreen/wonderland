//! Converts the most of a text by tables that are filled as its characters come up. What
//! needs more than one step is left to the caller: bytes that are no character and a
//! character that the target lacks, unless they are dropped, and some replacements.
use bu_locale::charset::{Charset, Decoder, Encoder, Error};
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
    /// Whether the high byte is the first one, and whether two units can be one character.
    Utf16(bool, bool),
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

/// What becomes of the bytes of ASCII.
#[derive(Clone, Copy)]
enum Ascii {
    /// They stay as they are.
    Same,
    /// Each gets a byte that is 0, before it if this is true.
    Wide(bool),
    /// Each has had such a byte, and loses it.
    Narrow(bool),
    /// They need the tables.
    Other,
}

/// How many bytes are read before the output grows again. The first ones are few, as this
/// can start anew at each character that is left to the caller.
const WINDOW: usize = 4096;
const FIRST: usize = 64;

/// What is written for a character past those of 16 bits.
#[derive(Clone, Copy, Default)]
struct Far {
    c: u32,
    bytes: [u8; 4],
    /// How many bytes that is. None means that the caller has to see to it.
    length: Option<u8>,
    is_absent: bool,
    is_replaced: bool,
}
/// How many of those are kept. The last bits of a character choose its place.
const FAR: usize = 1024;

pub struct Bulk {
    from: Decoder,
    to: Encoder,
    translit: Option<Rc<Translit>>,
    source: Source,
    target: Target,
    ascii: Ascii,
    is_same: bool,
    /// For each byte, the character. For Source::Bytes, what is written for it.
    single: [u32; 256],
    /// For each pair of bytes, the character.
    double: Vec<u32>,
    /// For each character of 16 bits, what is written for it.
    cells: Vec<u32>,
    /// The same for others.
    far: Box<[Far; FAR]>,
}

impl Bulk {
    /// None for the sets in which a character depends on those before or after it.
    pub fn new(from: &Decoder, to: &Encoder, translit: Option<&Rc<Translit>>) -> Option<Self> {
        if !from.is_plain() || !to.is_plain() {
            return None;
        }
        let source = match from.charset {
            Charset::Utf8 => Source::Utf8,
            Charset::Utf16(big) => Source::Utf16(big, true),
            Charset::Ucs2(big) => Source::Utf16(big, false),
            Charset::Utf32(big) => Source::Utf32(big),
            Charset::EastAsian(_) | Charset::Johab | Charset::Extra(_) => Source::Double,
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
            ascii: Ascii::Other,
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
            far: Box::new([Far::default(); FAR]),
        };
        let is_read =
            (0..128).all(|byte| bulk.from.next(&[byte]) == Ok((Some(char::from(byte)), 1)));
        let is_written = (0..128).all(|byte| bulk.fill(byte.into()) == cell(&[byte]));
        bulk.ascii = match (source, target) {
            (_, Target::Utf16(big)) if is_read => Ascii::Wide(big),
            _ if is_read && is_written => Ascii::Same,
            (Source::Utf16(big, _), _) if is_written => Ascii::Narrow(big),
            _ => Ascii::Other,
        };
        Some(bulk)
    }

    /// Write what the start of the input stands for, and say how many bytes that was.
    /// With `drop` it passes over what the target lacks.
    pub fn run(&mut self, input: &[u8], out: &mut Vec<u8>, drop: bool, seen: &mut Seen) -> usize {
        let mut read = 0;
        while self.is_same {
            let rest = &input[read..];
            let valid = match std::str::from_utf8(rest) {
                Ok(_) => rest.len(),
                Err(e) => e.valid_up_to(),
            };
            out.extend(&rest[..valid]);
            read += valid;
            let wrong = if drop { self.wrong(&input[read..]) } else { 0 };
            if wrong == 0 {
                return read;
            }
            seen.dropped = true;
            read += wrong;
        }
        let mut size = FIRST;
        while read < input.len() {
            // No byte stands for more than four, and the last step can pass the end.
            let end = input.len().min(read + size);
            size = WINDOW;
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
            Source::Utf16(big, pairs) => self.write(step, |_, input| {
                let unit = |bytes| {
                    u32::from(match big {
                        true => u16::from_be_bytes(bytes),
                        false => u16::from_le_bytes(bytes),
                    })
                };
                let first = unit(*input.first_chunk()?);
                if !(0xd800..0xe000).contains(&first) {
                    return Some((first, 2));
                }
                if first >= 0xdc00 || !pairs {
                    return None;
                }
                let second = unit(*input[2..].first_chunk()?);
                if !(0xdc00..0xe000).contains(&second) {
                    return None;
                }
                Some((0x10000 + ((first & 0x3ff) << 10 | second & 0x3ff), 4))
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
            if byte < 128 && step.ascii(self.ascii) {
                continue;
            }
            let at = usize::from(byte);
            if self.single[at] == NEW {
                self.single[at] = match self.from.next(&[byte]) {
                    Ok((Some(c), 1)) => self.fill(c.into()),
                    // Dropping the byte is the same as dropping what it stands for.
                    Err(Error::Invalid(1)) => ABSENT,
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
            Target::Utf32(big) => loop {
                let mut own = step.own();
                while own.next().is_some() {
                    let Some((c, length)) = next(self, &own.input[own.read..]) else {
                        break;
                    };
                    let bytes = if big {
                        c.to_be_bytes()
                    } else {
                        c.to_le_bytes()
                    };
                    own.out[own.written..][..4].copy_from_slice(&bytes);
                    own.written += 4;
                    own.read += length;
                }
                (step.read, step.written) = (own.read, own.written);
                if !self.others(step, &next) {
                    return;
                }
            },
        }
    }

    fn each(
        &mut self,
        step: &mut Step,
        next: impl Fn(&mut Self, &[u8]) -> Option<(u32, usize)>,
        cell: impl Fn(&mut Self, u32) -> u32,
    ) {
        // Each way gets a loop of its own.
        match self.ascii {
            Ascii::Narrow(big) => self.each_by(step, next, cell, |own, _| own.narrow(big)),
            ascii => self.each_by(step, next, cell, |own, byte| byte < 128 && own.ascii(ascii)),
        }
    }

    #[inline(always)]
    fn each_by(
        &mut self,
        step: &mut Step,
        next: impl Fn(&mut Self, &[u8]) -> Option<(u32, usize)>,
        cell: impl Fn(&mut Self, u32) -> u32,
        ascii: impl Fn(&mut Step, u8) -> bool,
    ) {
        loop {
            let mut own = step.own();
            while let Some(byte) = own.next() {
                if ascii(&mut own, byte) {
                    continue;
                }
                let Some((c, length)) = next(self, &own.input[own.read..]) else {
                    // One wrong byte or two among good ones are passed over here.
                    let wrong = match own.input[own.read..] {
                        [_, 0..0x80, _, _, ..] => 1,
                        [_, 0x80..0xc2, 0..0x80, _, ..] => 2,
                        _ => break,
                    };
                    if !own.drop || !self.is_utf8() {
                        break;
                    }
                    own.read += wrong;
                    own.seen.dropped = true;
                    continue;
                };
                if !own.put(cell(self, c), length) {
                    break;
                }
            }
            (step.read, step.written) = (own.read, own.written);
            if !self.others(step, &next) {
                return;
            }
        }
    }

    fn is_utf8(&self) -> bool {
        matches!(self.source, Source::Utf8)
    }

    /// Convert a run of characters past those of 16 bits, and pass over bytes that are no
    /// character. False means that this is the end, or that the next one is for the caller.
    #[inline(never)]
    fn others(
        &mut self,
        step: &mut Step,
        next: &impl Fn(&mut Self, &[u8]) -> Option<(u32, usize)>,
    ) -> bool {
        let start = step.read;
        while step.next().is_some() {
            let is_done = match next(self, &step.input[step.read..]) {
                Some((c @ 0x10000.., length)) => self.far(step, c, length),
                Some(_) => return step.read > start,
                None => self.skip(step),
            };
            if !is_done {
                break;
            }
        }
        false
    }

    /// How many bytes at the start of the input are no character, if that is certain. They
    /// have none that the tables or the caller's one step would read.
    #[inline]
    fn wrong(&mut self, input: &[u8]) -> usize {
        match (self.source, input) {
            // With four bytes there is no doubt whether more would make a character of them.
            (Source::Utf8, [_, rest @ .., _, _, _]) => {
                1 + rest
                    .iter()
                    .take_while(|byte| matches!(byte, 0x80..0xc2 | 0xf5..))
                    .count()
            }
            (Source::Utf16(big, _), [_, _, rest @ .., _, _]) => {
                let is_second = |unit: &&[u8]| unit[usize::from(!big)] & 0xfc == 0xdc;
                2 + 2 * rest.chunks_exact(2).take_while(is_second).count()
            }
            _ => match self.from.next(input) {
                Err(Error::Invalid(length)) => length,
                _ => 0,
            },
        }
    }

    /// Pass over bytes that are no character, if those are to be dropped.
    #[inline]
    fn skip(&mut self, step: &mut Step) -> bool {
        let wrong = if step.drop {
            self.wrong(&step.input[step.read..])
        } else {
            0
        };
        step.read += wrong;
        step.seen.dropped |= wrong > 0;
        wrong > 0
    }

    /// Write a character past those of 16 bits.
    #[inline]
    fn far(&mut self, step: &mut Step, c: u32, length: usize) -> bool {
        let bytes = match self.target {
            Target::Utf8 => {
                let part = |shift: u32| (c >> shift & 0x3f) as u8 | 0x80;
                [(c >> 18) as u8 | 0xf0, part(12), part(6), part(0)]
            }
            Target::Utf16(big) => {
                let c = c - 0x10000;
                let pair = (0xd800 | c >> 10) << 16 | 0xdc00 | c & 0x3ff;
                match big {
                    true => pair.to_be_bytes(),
                    false => pair.rotate_left(16).to_le_bytes(),
                }
            }
            Target::Utf32(big) => match big {
                true => c.to_be_bytes(),
                false => c.to_le_bytes(),
            },
            Target::Table => return self.far_table(step, c, length),
        };
        step.out[step.written..][..4].copy_from_slice(&bytes);
        step.written += 4;
        step.read += length;
        true
    }

    fn far_table(&mut self, step: &mut Step, c: u32, length: usize) -> bool {
        let at = c as usize % FAR;
        if self.far[at].c != c {
            self.far[at] = self.look(c);
        }
        let far = self.far[at];
        if far.is_absent && step.drop {
            step.read += length;
            step.seen.dropped = true;
            return true;
        }
        let Some(count) = far.length.filter(|_| !far.is_absent) else {
            return false;
        };
        step.out[step.written..][..4].copy_from_slice(&far.bytes);
        step.written += usize::from(count);
        step.read += length;
        step.seen.replaced |= far.is_replaced;
        true
    }

    fn look(&mut self, c: u32) -> Far {
        let mut text = Vec::new();
        let mut far = Far {
            c,
            ..Far::default()
        };
        let c = char::from_u32(c).unwrap_or_default();
        if !self.to.push(c, &mut text) && !super::is_tag(c) {
            match &self.translit {
                None => far.is_absent = true,
                Some(translit) => {
                    far.is_replaced = true;
                    let is_written = translit.is_alone(c)
                        && translit.replace(&[c], &mut self.to, &mut text).is_some();
                    if !is_written || text.is_empty() {
                        return far;
                    }
                }
            }
        }
        if let Some(space) = far.bytes.get_mut(..text.len()) {
            space.copy_from_slice(&text);
            far.length = Some(text.len() as u8);
        }
        far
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

/// The first character of a text in UTF-8.
#[inline(always)]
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
        0xf0..0xf5 => {
            let c = (first & 0x7) << 18 | next(1)? << 12 | next(2)? << 6 | next(3)?;
            (0x10000..0x110000).contains(&c).then_some((c, 4))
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
    /// The same step for a loop that calls nothing with it, so that it stays in registers.
    #[inline(always)]
    fn own(&mut self) -> Step<'_> {
        Step {
            out: &mut *self.out,
            seen: &mut *self.seen,
            ..*self
        }
    }

    #[inline]
    fn next(&self) -> Option<u8> {
        self.input[..self.end].get(self.read).copied()
    }

    /// Write what up to sixteen bytes of ASCII stand for. All sixteen are written, and only
    /// those of ASCII count. The caller has seen that the next one is less than 128.
    #[inline]
    fn ascii(&mut self, how: Ascii) -> bool {
        if matches!(how, Ascii::Other) {
            return false;
        }
        // One by itself, as a space between words of another script, is not worth it.
        let chunk = match self.input[self.read..].first_chunk::<16>() {
            Some(chunk) if chunk[1] < 128 => chunk,
            _ => return false,
        };
        let high = u128::from_le_bytes(*chunk) & u128::from_le_bytes([0x80; 16]);
        // The next step can begin before this is known, where it is guessed.
        let count = if high == 0 {
            16
        } else {
            high.trailing_zeros() as usize / 8
        };
        let out = &mut self.out[self.written..];
        self.written += match how {
            Ascii::Wide(big) => {
                for (pair, &byte) in out[..32].chunks_exact_mut(2).zip(chunk) {
                    pair.copy_from_slice(&if big { [0, byte] } else { [byte, 0] });
                }
                2 * count
            }
            _ => {
                out[..16].copy_from_slice(chunk);
                count
            }
        };
        self.read += count;
        true
    }

    /// Write what eight units of 16 bits stand for, if all are ASCII.
    #[inline]
    fn narrow(&mut self, big: bool) -> bool {
        let Some(chunk) = self.input[self.read..].first_chunk::<16>() else {
            return false;
        };
        let mask = if big { 0x80ff } else { 0xff80 } * (u128::MAX / 0xffff);
        if u128::from_le_bytes(*chunk) & mask != 0 {
            return false;
        }
        for (out, unit) in self.out[self.written..][..8]
            .iter_mut()
            .zip(chunk.chunks_exact(2))
        {
            *out = unit[usize::from(big)];
        }
        self.read += 16;
        self.written += 8;
        true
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
