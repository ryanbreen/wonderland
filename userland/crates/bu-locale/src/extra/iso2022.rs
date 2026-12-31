//! Encodings that go from set to set by the escape sequences of ISO 2022: ISO-2022-JP-2
//! (RFC 1554), ISO-2022-JP-3 (JIS X 0213), and ISO-2022-CN with its extension (RFC 1922).
use super::{give, paired, release, waiting, Read, State, Table, IN, OUT, PLANE, X0213};
use crate::charset::{Charset, Error};
use crate::east_asian::SETS;
use crate::korean;
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Set {
    Ascii,
    Roman,
    Kana,
    Jis0208,
    Jis0212,
    Gb2312,
    Ksc5601,
    Latin1,
    Greek,
    /// The first plane of JIS X 0213, and whether that is the edition of 2004.
    First(bool),
    Second,
    IsoIr165,
    /// A plane of CNS 11643.
    Cns(u8),
}
use Set::*;

/// Where a set goes: in use at once, or behind SO, SS2, or SS3.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Now,
    /// The number of the group from zero.
    Behind(usize),
}
use Group::*;

pub struct Family {
    /// Each escape sequence with its set. The first one of a set is written.
    sets: &'static [(&'static [u8], Group, Set)],
    /// The sets for a character that the set in use has not, the best one first.
    order: &'static [Set],
    /// What is behind the shifts in a text that does not say it.
    start: [u8; 3],
}

pub static JP_2: Family = Family {
    sets: &[
        (b"\x1b(B", Now, Ascii),
        (b"\x1b(J", Now, Roman),
        (b"\x1b$B", Now, Jis0208),
        (b"\x1b$@", Now, Jis0208),
        (b"\x1b$(D", Now, Jis0212),
        (b"\x1b$A", Now, Gb2312),
        (b"\x1b$(C", Now, Ksc5601),
        (b"\x1b(I", Now, Kana),
        (b"\x1b.A", Behind(1), Latin1),
        (b"\x1b.F", Behind(1), Greek),
    ],
    order: &[
        Ascii, Roman, Jis0208, Jis0212, Gb2312, Latin1, Greek, Ksc5601, Kana,
    ],
    start: [0; 3],
};
/// The orders for a text that says that it is Chinese or Korean.
const CHINESE: &[Set] = &[
    Ascii, Gb2312, Latin1, Greek, Jis0208, Jis0212, Roman, Ksc5601, Kana,
];
const KOREAN: &[Set] = &[
    Ascii, Ksc5601, Latin1, Greek, Jis0208, Jis0212, Roman, Gb2312, Kana,
];

pub static JP_3: Family = Family {
    sets: &[
        (b"\x1b(B", Now, Ascii),
        (b"\x1b(J", Now, Roman),
        (b"\x1b$B", Now, Jis0208),
        (b"\x1b$@", Now, Jis0208),
        (b"\x1b$(O", Now, First(false)),
        (b"\x1b$(Q", Now, First(true)),
        (b"\x1b$(P", Now, Second),
        (b"\x1b(I", Now, Kana),
    ],
    order: &[
        Ascii,
        Roman,
        Jis0208,
        First(false),
        First(true),
        Second,
        Kana,
    ],
    start: [0; 3],
};
pub static CN: Family = Family {
    sets: &[
        (b"\x1b$)A", Behind(0), Gb2312),
        (b"\x1b$)G", Behind(0), Cns(1)),
        (b"\x1b$*H", Behind(1), Cns(2)),
    ],
    order: &[Ascii, Gb2312, Cns(2), Cns(1)],
    start: [1, 3, 0],
};
pub static CN_EXT: Family = Family {
    sets: &[
        (b"\x1b$)A", Behind(0), Gb2312),
        (b"\x1b$)G", Behind(0), Cns(1)),
        (b"\x1b$)E", Behind(0), IsoIr165),
        (b"\x1b$*H", Behind(1), Cns(2)),
        (b"\x1b$+I", Behind(2), Cns(3)),
        (b"\x1b$+J", Behind(2), Cns(4)),
        (b"\x1b$+K", Behind(2), Cns(5)),
        (b"\x1b$+L", Behind(2), Cns(6)),
        (b"\x1b$+M", Behind(2), Cns(7)),
    ],
    order: &[
        Ascii,
        Gb2312,
        Cns(2),
        IsoIr165,
        Cns(1),
        Cns(3),
        Cns(4),
        Cns(5),
        Cns(6),
        Cns(7),
    ],
    start: [0; 3],
};

/// What ISO-IR-165 has over GB 2312.
static ISO_IR_165: Table = Table::new(&[(0, include_bytes!("iso-ir-165.bin"))], &[]);

/// The characters that JIS X 0213 got in 2004, by their cells.
const NEW: [u32; 10] = [
    0x2e21, 0x2f7e, 0x4f54, 0x4f7e, 0x7427, 0x7e7a, 0x7e7b, 0x7e7c, 0x7e7d, 0x7e7e,
];

/// The upper half of a part of ISO 8859.
fn upper(set: Set) -> Option<&'static [u16; 128]> {
    static MAPS: OnceLock<[Option<Charset>; 2]> = OnceLock::new();
    let maps = MAPS.get_or_init(|| ["ISO-8859-1", "ISO-8859-7"].map(Charset::parse));
    match maps[usize::from(set == Greek)] {
        Some(Charset::Single(_, map)) => Some(map),
        _ => None,
    }
}

impl Set {
    fn has_pairs_of_bytes(self) -> bool {
        !matches!(self, Ascii | Roman | Kana | Latin1 | Greek)
    }

    /// The character of one byte.
    fn single(self, byte: u8) -> Option<u32> {
        Some(match (self, byte) {
            (Roman, b'\\') => 0xa5,
            (Roman, b'~') => 0x203e,
            (Kana, 0x21..=0x5f) => 0xff61 - 0x21 + u32::from(byte),
            (Kana, 0x21..0x7f) => return None,
            (Latin1 | Greek, _) => match upper(self)?[usize::from(byte & 0x7f)] {
                0xffff => return None,
                c => c.into(),
            },
            _ => byte.into(),
        })
    }

    /// The character of two bytes from 0x21 to 0x7e.
    fn double(self, first: u8, second: u8) -> Option<u32> {
        let cell = u32::from(first - 0x21) * 94 + u32::from(second - 0x21);
        let (high, low) = (first | 0x80, second | 0x80);
        let known = |set: usize, bytes: &[u8]| Some(u32::from(SETS[set].decode(bytes).ok()?.0));
        match self {
            Jis0208 => SETS[3].read(cell).map(u32::from),
            Jis0212 => known(2, &[0x8f, high, low]),
            Gb2312 => known(4, &[high, low]),
            Ksc5601 => known(9, &[high, low]),
            First(_) => X0213.read(cell),
            Second => X0213.read(PLANE + cell),
            IsoIr165 => ISO_IR_165.read(cell).or_else(|| known(4, &[high, low])),
            Cns(plane) => known(11, &[0x8e, 0xa0 + plane, high, low]),
            _ => None,
        }
    }

    /// The bytes of a character, and how many they are.
    fn find(self, c: u32) -> Option<([u8; 2], usize)> {
        let two = |cell: u32| Some(([(cell / 94) as u8 + 0x21, (cell % 94) as u8 + 0x21], 2));
        let one = |byte: u32| Some(([byte as u8, 0], 1));
        // The last two bytes, if the set needs this many.
        let known = |set: usize, wanted: usize| {
            let (bytes, length) = SETS[set].encode(char::from_u32(c)?)?;
            let last = [bytes[wanted - 2] & 0x7f, bytes[wanted - 1] & 0x7f];
            (length == wanted).then_some((last, 2))
        };
        match (self, c) {
            (Ascii, ..0x80) => one(c),
            (Roman, 0xa5) => one(0x5c),
            (Roman, 0x203e) => one(0x7e),
            (Roman, 0x21..0x7f) if !matches!(c, 0x5c | 0x7e) => one(c),
            (Kana, 0xff61..=0xff9f) => one(c - 0xff61 + 0x21),
            (Latin1 | Greek, 0x80..0x1_0000) => {
                let at = upper(self)?.iter().position(|&own| u32::from(own) == c)?;
                (c != 0xffff).then_some(([at as u8, 0], 1))
            }
            (Jis0208, 0x80..) => known(3, 2),
            (Jis0212, _) => known(2, 3).filter(|(bytes, _)| bytes[0] != 0x0e),
            (Gb2312, _) => known(4, 2),
            (Ksc5601, 0x80..) => Some((korean::write(char::from_u32(c)?)?, 2)),
            (First(new), 0x80..) => {
                let cell = X0213.cell(c).filter(|&cell| cell < PLANE)?;
                let (bytes, length) = two(cell)?;
                let is_new = NEW.contains(&(u32::from(bytes[0]) << 8 | u32::from(bytes[1])));
                (new || !is_new).then_some((bytes, length))
            }
            (Second, 0x80..) => two(X0213.cell(c)?.checked_sub(PLANE)?),
            (IsoIr165, 0x80..) => match ISO_IR_165.cell(c) {
                Some(cell) => two(cell),
                None => known(4, 2).filter(|(bytes, _)| {
                    let cell = u32::from(bytes[0] - 0x21) * 94 + u32::from(bytes[1] - 0x21);
                    ISO_IR_165.read(cell).is_none()
                }),
            },
            (Cns(1), 0x80..) => known(11, 2),
            (Cns(plane), 0x80..) => {
                let (bytes, _) = SETS[11].encode(char::from_u32(c)?)?;
                (bytes[..2] == [0x8e, 0xa0 + plane])
                    .then_some(([bytes[2] & 0x7f, bytes[3] & 0x7f], 2))
            }
            _ => None,
        }
    }
}

impl Family {
    /// Whether SO and SI go to the first group and back to ASCII.
    fn has_shifts(&self) -> bool {
        self.sets[0].1 == Behind(0)
    }

    /// The set with a number in a state, which are from one.
    fn at(&self, number: u8) -> Option<Set> {
        Some(self.sets.get(usize::from(number).checked_sub(1)?)?.2)
    }

    /// The number of a set, for a state.
    fn number(&self, set: Set) -> usize {
        1 + self.sets.iter().position(|row| row.2 == set).unwrap_or(0)
    }

    /// The set in use.
    fn now(&self, state: &State) -> Option<Set> {
        match (self.has_shifts(), state.set) {
            (true, 0) => Some(Ascii),
            (true, _) => self.at(state.groups[0]),
            (false, number) => self.at(number.max(1)),
        }
    }

    /// The best set for a character, and its bytes there.
    fn choose(&self, state: &State, c: u32) -> Option<(Set, [u8; 2], usize)> {
        let try_ = |set: Set| set.find(c).map(|(bytes, length)| (set, bytes, length));
        // The others keep the order of ASCII at the end of a line, and a space ends every set.
        if let Some(found) = try_(Ascii).filter(|_| self.has_shifts() || c <= 0x20 || c == 0x7f) {
            return Some(found);
        }
        let own = match self.has_shifts() {
            true => self.at(state.groups[0]),
            false => self.now(state),
        };
        let order = match state.language.map(|b| b.to_ascii_lowercase()) {
            _ if self.has_shifts() => self.order,
            [b'z', b'h'] => CHINESE,
            [b'k', b'o'] => KOREAN,
            [b'j', b'a'] => self.order,
            _ => {
                let own = own.into_iter().chain(self.at(state.groups[1]));
                if let Some(found) = own.into_iter().find_map(try_) {
                    return Some(found);
                }
                self.order
            }
        };
        if self.has_shifts() {
            if let Some(found) = own.and_then(try_) {
                return Some(found);
            }
            // A set behind SS2 leaves the one behind SO where it is.
            if own == Some(Cns(1)) {
                if let Some(found) = try_(Cns(2)) {
                    return Some(found);
                }
            }
        }
        order.iter().copied().find_map(try_)
    }
}

/// How the characters behind SS2 and SS3 begin.
const SHIFTS: [&[u8]; 2] = [b"\x1bN", b"\x1bO"];

fn is_code(byte: u8) -> bool {
    (0x21..0x7f).contains(&byte)
}

pub fn read(family: &Family, state: &mut State, input: &[u8]) -> Read {
    if let Some(second) = waiting(state) {
        return Ok(second);
    }
    let first = *input.first().ok_or(Error::Short)?;
    if family.has_shifts() && state.letters == 0 {
        (state.groups, state.letters) = (family.start, 1);
    }
    if first == 0x1b {
        for (number, (escape, group, _)) in (1..).zip(family.sets) {
            if input.starts_with(escape) {
                match group {
                    Now => state.set = number,
                    Behind(group) => state.groups[*group] = number,
                }
                return Ok((None, escape.len()));
            }
        }
        // Without shifts the reference waits for this many bytes, whatever they are.
        if input.len() < 3 && !family.has_shifts() {
            return Err(Error::Short);
        }
        if family.sets.iter().any(|row| row.0.starts_with(input)) {
            return Err(Error::Short);
        }
        for (shift, &number) in SHIFTS.iter().zip(&state.groups[1..]) {
            let Some(set) = family.at(number).filter(|_| input.starts_with(shift)) else {
                continue;
            };
            if set.has_pairs_of_bytes() {
                let [first, second] = *input[2..].first_chunk().ok_or(Error::Short)?;
                let is_code = is_code(first) && is_code(second);
                let c = is_code.then(|| set.double(first, second)).flatten();
                // How much is passed over is as in the reference.
                let wrong = if family.start[0] == 0 { 4 } else { 2 };
                return give(state, c.ok_or(Error::Invalid(wrong))?, 4);
            }
            let byte = *input.get(2).ok_or(Error::Short)?;
            let c = set
                .single(byte)
                .filter(|_| (0x20..0x80).contains(&byte) || set == Latin1);
            let wrong = if (0x20..0x80).contains(&byte) { 3 } else { 1 };
            return give(state, c.ok_or(Error::Invalid(wrong))?, 3);
        }
    }
    if family.has_shifts() {
        match first {
            OUT if state.groups[0] == 0 => return Err(Error::Invalid(1)),
            OUT | IN => {
                state.set = (first == OUT).into();
                return Ok((None, 1));
            }
            _ if state.set != 0 && !is_code(first) => return Err(Error::Invalid(1)),
            _ => (),
        }
    }
    let set = family.now(state).unwrap_or(Ascii);
    if !set.has_pairs_of_bytes() || first <= 0x20 || first == 0x7f {
        let c = match first {
            0x80.. => None,
            _ => set.single(first),
        };
        return give(state, c.ok_or(Error::Invalid(1))?, 1);
    }
    if first >= 0x80 {
        return Err(Error::Invalid(1));
    }
    let second = *input.get(1).ok_or(Error::Short)?;
    let c = is_code(second).then(|| set.double(first, second)).flatten();
    give(state, c.ok_or(Error::Invalid(1))?, 2)
}

/// Use a set for what is written next.
fn turn(family: &Family, state: &mut State, set: Set, out: &mut Vec<u8>) {
    if family.has_shifts() && set == Ascii {
        if state.set != 0 {
            out.push(IN);
            state.set = 0;
        }
        return;
    }
    let number = family.number(set);
    let (escape, group, _) = family.sets[number - 1];
    let number = number as u8;
    match group {
        Now => {
            if state.set.max(1) != number {
                out.extend(escape);
                state.set = number;
            }
        }
        Behind(group) => {
            let is_new = state.groups[group] != number;
            if is_new {
                out.extend(escape);
                state.groups[group] = number;
            }
            match group {
                // Some readers take a new set only at the next shift, so that comes again.
                0 if state.set == 0 || is_new => {
                    out.push(OUT);
                    state.set = 1;
                }
                0 => (),
                _ => out.extend(SHIFTS[group - 1]),
            }
        }
    }
}

fn put(family: &Family, state: &mut State, c: u32, out: &mut Vec<u8>) -> bool {
    let Some((set, bytes, length)) = family.choose(state, c) else {
        return false;
    };
    turn(family, state, set, out);
    out.extend(&bytes[..length]);
    if c == u32::from(b'\n') {
        // The sets have to be named again on each line.
        state.groups = [0; 3];
    }
    true
}

pub fn write(family: &'static Family, state: &mut State, c: char, out: &mut Vec<u8>) -> bool {
    if family.has_shifts() {
        return put(family, state, c.into(), out);
    }
    if family.order.contains(&Second) {
        return paired(&X0213, state, c, out, |state, c, out| {
            put(&JP_3, state, c, out)
        });
    }
    // The tags of Unicode say the language of a text (RFC 2482).
    match (c, state.letters) {
        ('\u{e0001}', _) => (state.language, state.letters) = ([0; 2], 1),
        ('\u{e007f}', _) => (state.language, state.letters) = ([0; 2], 0),
        ('\u{e0020}'..'\u{e007f}', at @ 1..3) => {
            state.language[usize::from(at) - 1] = c as u8;
            state.letters += 1;
        }
        ('\u{e0020}'..'\u{e007f}', _) => (),
        (_, at) => {
            if (1..3).contains(&at) {
                state.language = [0; 2];
            }
            state.letters = 0;
            return put(family, state, c.into(), out);
        }
    }
    true
}

pub fn finish(family: &'static Family, state: &mut State, out: &mut Vec<u8>) {
    release(state, out, |state, c, out| put(&JP_3, state, c, out));
    turn(family, state, Ascii, out);
}
