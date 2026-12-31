//! The character sets that no locale has, for a converter: the code pages of IBM with
//! characters of two bytes, JIS X 0213, more sets with escape sequences, and TSCII.
//!
//! `Charset::parse` does not know them, so that a program which only follows its locale does
//! not carry their tables. Those are packed (see generate_extra.py, which names their
//! sources), and each is unpacked the first time that it is used.
use crate::charset::{Charset, Error};
use crate::east_asian::unpack;
use std::sync::OnceLock;

mod iso2022;
mod tscii;

/// What a converter knows after the characters so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    /// The set in use, by a number of its own in each kind of encoding.
    set: u8,
    /// The sets that a shift leads to, or zero.
    groups: [u8; 3],
    /// The language of the text, if it says so, and how many letters of it came.
    language: [u8; 2],
    letters: u8,
    /// A character that may be the first of a pair, in an encoder.
    held: Option<char>,
    /// The second character of a pair, and the bytes of both, in a decoder.
    second: Option<(char, u8)>,
    /// Bytes that can still become others, and how many they are.
    bytes: [u8; 3],
    length: u8,
}

type Read = Result<(Option<char>, usize), Error>;

pub struct Extra {
    pub names: &'static [&'static str],
    /// Whether each character is converted for itself, whatever comes before or after it.
    pub is_plain: bool,
    pub read: fn(&mut State, &[u8]) -> Read,
    pub write: fn(&mut State, char, &mut Vec<u8>) -> bool,
    pub finish: fn(&mut State, &mut Vec<u8>),
    /// Whether what follows this character can make another one of it.
    pub goes_on: fn(char) -> bool,
}
impl core::fmt::Debug for Extra {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.names[0])
    }
}

/// The set with this name, among these and all others.
pub fn parse(name: &str) -> Option<Charset> {
    Charset::parse(name).or_else(|| {
        let has = |set: &&Extra| {
            set.names
                .iter()
                .any(|known| crate::charset::is_name(name, known))
        };
        EXTRAS.iter().find(has).map(Charset::Extra)
    })
}

/// The names of all sets here.
pub fn names() -> impl Iterator<Item = &'static str> {
    EXTRAS.iter().flat_map(|set| set.names).copied()
}

/// A page of EBCDIC, with SO and SI around its characters of two bytes.
macro_rules! host {
    ($table:ident, $($name:literal),+) => {
        Extra {
            names: &[$($name),+],
            is_plain: false,
            read: |state, input| read_host(&$table, state, input),
            write: |state, c, out| {
                paired(&$table, state, c, out, |state, c, out| write_host(&$table, state, c, out))
            },
            finish: |state, out| {
                release(state, out, |state, c, out| write_host(&$table, state, c, out));
                turn_host(state, 0, out);
            },
            goes_on: |_| false,
        }
    };
}
/// A page of a personal computer, in which the first byte says how many there are.
macro_rules! page {
    ($table:ident, $($name:literal),+) => {
        Extra {
            names: &[$($name),+],
            is_plain: true,
            read: |_, input| read_page(&$table, input),
            write: |_, c, out| write_page(&$table, c, out),
            finish: |_, _| (),
            goes_on: |_| false,
        }
    };
}
macro_rules! x0213 {
    ($read:ident, $write:ident, $($name:literal),+) => {
        Extra {
            names: &[$($name),+],
            is_plain: false,
            read: $read,
            write: |state, c, out| paired(&X0213, state, c, out, |_, c, out| $write(c, out)),
            finish: |state, out| release(state, out, |_, c, out| $write(c, out)),
            goes_on: |_| false,
        }
    };
}
macro_rules! escapes {
    ($family:ident, $($name:literal),+) => {
        Extra {
            names: &[$($name),+],
            is_plain: false,
            read: |state, input| iso2022::read(&iso2022::$family, state, input),
            write: |state, c, out| iso2022::write(&iso2022::$family, state, c, out),
            finish: |state, out| iso2022::finish(&iso2022::$family, state, out),
            goes_on: |_| false,
        }
    };
}

/// The names are those that `iconv -l` of Debian 13 lists.
static EXTRAS: [Extra; 19] = [
    host!(IBM930, "IBM930", "IBM-930", "CP930", "CSIBM930"),
    host!(IBM933, "IBM933", "IBM-933", "CP933", "CSIBM933"),
    host!(IBM935, "IBM935", "IBM-935", "CP935", "CSIBM935"),
    host!(IBM937, "IBM937", "IBM-937", "CP937", "CSIBM937"),
    host!(IBM939, "IBM939", "IBM-939", "CP939", "CSIBM939"),
    host!(IBM1364, "IBM1364", "IBM-1364", "CP1364", "CSIBM1364"),
    host!(IBM1371, "IBM1371", "IBM-1371", "CP1371", "CSIBM1371"),
    host!(IBM1388, "IBM1388", "IBM-1388", "CP1388", "CSIBM1388"),
    host!(IBM1390, "IBM1390", "IBM-1390", "CP1390", "CSIBM1390"),
    host!(IBM1399, "IBM1399", "IBM-1399", "CP1399", "CSIBM1399"),
    page!(IBM932, "IBM932", "IBM-932", "CSIBM932"),
    page!(IBM943, "IBM943", "IBM-943", "CSIBM943"),
    x0213!(read_euc, write_euc, "EUC-JISX0213"),
    x0213!(
        read_shift_jis,
        write_shift_jis,
        "SHIFT_JISX0213",
        "SHIFTJISX0213"
    ),
    escapes!(JP_2, "ISO-2022-JP-2", "ISO2022JP2", "CSISO2022JP2"),
    escapes!(JP_3, "ISO-2022-JP-3"),
    escapes!(CN, "ISO-2022-CN", "ISO2022CN", "CSISO2022CN"),
    escapes!(CN_EXT, "ISO-2022-CN-EXT", "ISO2022CNEXT"),
    Extra {
        names: &["TSCII"],
        is_plain: false,
        read: tscii::read,
        write: tscii::write,
        finish: tscii::finish,
        goes_on: tscii::goes_on,
    },
];

/// The characters of two that one code stands for, in the order of JIS X 0213. A grid has a
/// number from PAIR on for each, as no character has those.
const PAIRS: [(char, char); 25] = [
    ('か', MARK),
    ('き', MARK),
    ('く', MARK),
    ('け', MARK),
    ('こ', MARK),
    ('カ', MARK),
    ('キ', MARK),
    ('ク', MARK),
    ('ケ', MARK),
    ('コ', MARK),
    ('セ', MARK),
    ('ツ', MARK),
    ('ト', MARK),
    ('ㇷ', MARK),
    ('æ', '\u{300}'),
    ('ɔ', '\u{300}'),
    ('ɔ', '\u{301}'),
    ('ʌ', '\u{300}'),
    ('ʌ', '\u{301}'),
    ('ə', '\u{300}'),
    ('ə', '\u{301}'),
    ('ɚ', '\u{300}'),
    ('ɚ', '\u{301}'),
    ('˩', '˥'),
    ('˥', '˩'),
];
const MARK: char = '\u{309a}';
const PAIR: u32 = 0xd800;

/// What a character has in `written` that a set does not write.
const ABSENT: u32 = 0x10000;

/// The cells of a set.
struct Table {
    /// Packed grids with the cell where each starts. A later one counts.
    layers: &'static [(u32, &'static [u8])],
    /// For some characters, one more than the cell that they are written as. The others go by
    /// the last cell that has them.
    written: &'static [u8],
    grid: OnceLock<(Vec<u32>, Vec<u32>)>,
}
impl Table {
    const fn new(layers: &'static [(u32, &'static [u8])], written: &'static [u8]) -> Self {
        Self {
            layers,
            written,
            grid: OnceLock::new(),
        }
    }

    /// The character of each cell, and one more than the cell of each character.
    fn grid(&self) -> &(Vec<u32>, Vec<u32>) {
        self.grid.get_or_init(|| {
            let mut chars = Vec::new();
            for &(start, packed) in self.layers {
                unpack(&mut chars, start, packed);
            }
            let last = chars.iter().max().map_or(0, |&c| c as usize);
            let mut cells = vec![0; last + 1];
            for (&c, cell) in chars.iter().zip(1..).filter(|(&c, _)| c != 0) {
                cells[c as usize] = cell;
            }
            if !self.written.is_empty() {
                let mut written = Vec::new();
                unpack(&mut written, 0, self.written);
                cells.resize(cells.len().max(written.len()), 0);
                for (&cell, own) in written
                    .iter()
                    .zip(&mut cells)
                    .filter(|(&cell, _)| cell != 0)
                {
                    *own = if cell == ABSENT { 0 } else { cell };
                }
            }
            (chars, cells)
        })
    }

    /// The character of a cell, or the number of a pair.
    fn read(&self, cell: u32) -> Option<u32> {
        let c = self.grid().0.get(cell as usize).copied();
        c.filter(|&c| c != 0)
    }

    fn cell(&self, c: u32) -> Option<u32> {
        self.grid().1.get(c as usize)?.checked_sub(1)
    }
}

macro_rules! packed {
    ($name:literal) => {
        include_bytes!(concat!("extra/", $name, ".bin"))
    };
}
static IBM930: Table = Table::new(&[(0, packed!("ibm930"))], packed!("ibm930-written"));
static IBM939: Table = Table::new(
    &[(0, packed!("ibm930")), (0, packed!("ibm939"))],
    packed!("ibm939-written"),
);
static IBM933: Table = Table::new(&[(0, packed!("ibm933"))], packed!("ibm933-written"));
static IBM1364: Table = Table::new(
    &[(0, packed!("ibm933")), (0, packed!("ibm1364"))],
    packed!("ibm1364-written"),
);
static IBM935: Table = Table::new(&[(0, packed!("ibm935"))], packed!("ibm935-written"));
static IBM1388: Table = Table::new(
    &[(0, packed!("ibm935")), (0, packed!("ibm1388"))],
    packed!("ibm1388-written"),
);
static IBM937: Table = Table::new(&[(0, packed!("ibm937"))], packed!("ibm937-written"));
static IBM1371: Table = Table::new(
    &[(0, packed!("ibm937")), (0, packed!("ibm1371"))],
    packed!("ibm1371-written"),
);
static IBM1390: Table = Table::new(&[(0, packed!("ibm1390"))], packed!("ibm1390-written"));
static IBM1399: Table = Table::new(
    &[(0, packed!("ibm1390")), (0, packed!("ibm1399"))],
    packed!("ibm1399-written"),
);
const JIS_X_0208: &[u8] = include_bytes!("east_asian/jis0208.bin");
const CP932: &[u8] = include_bytes!("east_asian/cp932.bin");
static IBM932: Table = Table::new(
    &[(256, JIS_X_0208), (256, CP932), (0, packed!("ibm932"))],
    packed!("ibm932-written"),
);
static IBM943: Table = Table::new(
    &[
        (256, JIS_X_0208),
        (256, CP932),
        (0, packed!("ibm932")),
        (0, packed!("ibm943")),
    ],
    packed!("ibm943-written"),
);
/// Two planes of 94 rows.
static X0213: Table = Table::new(&[(0, JIS_X_0208), (0, packed!("jisx0213"))], &[]);
const PLANE: u32 = 94 * 94;

/// Give a character that was read, or the first one of a pair.
fn give(state: &mut State, c: u32, length: u8) -> Read {
    if let Some(c) = char::from_u32(c) {
        return Ok((Some(c), length.into()));
    }
    let pair = PAIRS.get(c.wrapping_sub(PAIR) as usize);
    let &(first, second) = pair.ok_or(Error::Invalid(length.into()))?;
    state.second = Some((second, length));
    Ok((Some(first), 0))
}
/// The second character of a pair, once the first one was given.
fn waiting(state: &mut State) -> Option<(Option<char>, usize)> {
    let (c, length) = state.second.take()?;
    Some((Some(c), length.into()))
}

type Put = fn(&mut State, u32, &mut Vec<u8>) -> bool;

/// Write a character, which can be one half of a pair. It is held back only where the set has
/// it by itself and as the first of a pair too, so what is held can always be written.
fn paired(table: &Table, state: &mut State, c: char, out: &mut Vec<u8>, put: Put) -> bool {
    let find = |is: &dyn Fn(char, char) -> bool| {
        let mut pairs = (PAIR..).zip(PAIRS);
        let found = pairs.find(|&(code, (a, b))| is(a, b) && table.cell(code).is_some());
        found.map(|(code, _)| code)
    };
    if let Some(first) = state.held.take() {
        if let Some(code) = find(&|a, b| (a, b) == (first, c)) {
            return put(state, code, out);
        }
        put(state, first.into(), out);
    }
    let can_begin = matches!(c, 'æ' | 'ɔ'..='˩' | 'か'..='ㇷ');
    if can_begin && find(&|a, _| a == c).is_some() && table.cell(c.into()).is_some() {
        state.held = Some(c);
        return true;
    }
    put(state, c.into(), out)
}
/// Write what is held back.
fn release(state: &mut State, out: &mut Vec<u8>, put: Put) {
    if let Some(first) = state.held.take() {
        put(state, first.into(), out);
    }
}

const OUT: u8 = 0x0e;
const IN: u8 = 0x0f;

fn read_host(table: &Table, state: &mut State, input: &[u8]) -> Read {
    if let Some(second) = waiting(state) {
        return Ok(second);
    }
    let first = *input.first().ok_or(Error::Short)?;
    if matches!(first, OUT | IN) {
        state.set = (first == OUT).into();
        return Ok((None, 1));
    }
    if state.set == 0 {
        if first == 0 {
            return Ok((Some('\0'), 1));
        }
        let c = table.read(first.into()).ok_or(Error::Invalid(1))?;
        return give(state, c, 1);
    }
    let second = *input.get(1).ok_or(Error::Short)?;
    let is_code = (0x40..=0xfe).contains(&first.min(second)) && first.max(second) < 0xff;
    let cell = is_code.then(|| 256 + u32::from(first - 0x40) * 191 + u32::from(second - 0x40));
    let c = cell.and_then(|cell| table.read(cell));
    give(state, c.ok_or(Error::Invalid(2))?, 2)
}
fn turn_host(state: &mut State, set: u8, out: &mut Vec<u8>) {
    if state.set != set {
        out.push(if set == 1 { OUT } else { IN });
        state.set = set;
    }
}
fn write_host(table: &Table, state: &mut State, c: u32, out: &mut Vec<u8>) -> bool {
    let Some(cell) = (if c == 0 { Some(0) } else { table.cell(c) }) else {
        return false;
    };
    match cell.checked_sub(256) {
        Some(cell) => {
            turn_host(state, 1, out);
            out.extend([(cell / 191) as u8 + 0x40, (cell % 191) as u8 + 0x40]);
        }
        None => {
            turn_host(state, 0, out);
            out.push(cell as u8);
        }
    }
    true
}

/// The cell of two bytes of Shift_JIS, among rows of 188.
fn shift_jis(first: u8, second: u8) -> Option<u32> {
    if !matches!(second, 0x40..=0x7e | 0x80..=0xfc) {
        return None;
    }
    let row = u32::from(first) - if first < 0xa0 { 0x81 } else { 0xc1 };
    Some(row * 188 + u32::from(second) - 0x40 - u32::from(second > 0x7f))
}
fn write_double(cell: u32) -> [u8; 2] {
    let (row, column) = ((cell / 188) as u8, (cell % 188) as u8);
    let first = row + if row < 31 { 0x81 } else { 0xc1 };
    [first, column + 0x40 + u8::from(column >= 0x3f)]
}

fn read_page(table: &Table, input: &[u8]) -> Read {
    let first = *input.first().ok_or(Error::Short)?;
    if !matches!(first, 0x81..=0x9f | 0xe0..=0xfc) {
        let c = if first == 0 {
            Some(0)
        } else {
            table.read(first.into())
        };
        let c = c.and_then(char::from_u32).ok_or(Error::Invalid(1))?;
        return Ok((Some(c), 1));
    }
    let second = *input.get(1).ok_or(Error::Short)?;
    let cell = shift_jis(first, second).ok_or(Error::Invalid(2))?;
    let c = table.read(256 + cell).and_then(char::from_u32);
    c.map(|c| (Some(c), 2)).ok_or(Error::Invalid(2))
}
fn write_page(table: &Table, c: char, out: &mut Vec<u8>) -> bool {
    let cell = match c {
        '\0' => Some(0),
        c => table.cell(c.into()),
    };
    match cell.map(|cell| (cell, cell.checked_sub(256))) {
        Some((_, Some(cell))) => out.extend(write_double(cell)),
        Some((byte, None)) => out.push(byte as u8),
        None => return false,
    }
    true
}

fn kana(byte: u8) -> Option<u32> {
    let is_kana = (0xa1..=0xdf).contains(&byte);
    is_kana.then(|| 0xff61 - 0xa1 + u32::from(byte))
}

fn read_euc(state: &mut State, input: &[u8]) -> Read {
    if let Some(second) = waiting(state) {
        return Ok(second);
    }
    let first = *input.first().ok_or(Error::Short)?;
    let (plane, at) = match first {
        ..0x80 => return Ok((Some(first.into()), 1)),
        0x8f => (PLANE, 1),
        0x8e | 0xa1..=0xfe => (0, 0),
        _ => return Err(Error::Invalid(1)),
    };
    let row = *input.get(at).ok_or(Error::Short)?;
    let column = *input.get(at + 1).ok_or(Error::Short)?;
    if first == 0x8e {
        return give(state, kana(column).ok_or(Error::Invalid(1))?, 2);
    }
    let is_code = (0xa1..=0xfe).contains(&row) && (0xa1..=0xfe).contains(&column);
    let cell = is_code.then(|| plane + u32::from(row - 0xa1) * 94 + u32::from(column - 0xa1));
    let c = cell.and_then(|cell| X0213.read(cell));
    give(state, c.ok_or(Error::Invalid(1))?, at as u8 + 2)
}
fn write_euc(c: u32, out: &mut Vec<u8>) -> bool {
    match c {
        ..0x80 => out.push(c as u8),
        0xff61..=0xff9f => out.extend([0x8e, (c - 0xff61 + 0xa1) as u8]),
        _ => {
            let Some(cell) = X0213.cell(c) else {
                return false;
            };
            if cell >= PLANE {
                out.push(0x8f);
            }
            out.extend([(cell / 94 % 94) as u8 + 0xa1, (cell % 94) as u8 + 0xa1]);
        }
    }
    true
}

/// The rows of the second plane that Shift_JIS has, in their order there.
const ROWS: [u8; 26] = [
    1, 8, 3, 4, 5, 12, 13, 14, 15, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93,
    94,
];

fn read_shift_jis(state: &mut State, input: &[u8]) -> Read {
    if let Some(second) = waiting(state) {
        return Ok(second);
    }
    let first = *input.first().ok_or(Error::Short)?;
    match first {
        b'\\' => return Ok((Some('\u{a5}'), 1)),
        b'~' => return Ok((Some('\u{203e}'), 1)),
        ..0x80 => return Ok((Some(first.into()), 1)),
        0x81..=0x9f | 0xe0..=0xfc => (),
        0x80.. => return give(state, kana(first).ok_or(Error::Invalid(1))?, 1),
    }
    let second = *input.get(1).ok_or(Error::Short)?;
    let mut cell = shift_jis(first, second).ok_or(Error::Invalid(1))?;
    if let Some(cell_there) = cell.checked_sub(PLANE) {
        let row = u32::from(ROWS[cell_there as usize / 94]) - 1;
        cell = PLANE + row * 94 + cell_there % 94;
    }
    give(state, X0213.read(cell).ok_or(Error::Invalid(1))?, 2)
}
fn write_shift_jis(c: u32, out: &mut Vec<u8>) -> bool {
    match c {
        ..0x80 => out.push(c as u8),
        0xa5 => out.push(b'\\'),
        0x203e => out.push(b'~'),
        0xff61..=0xff9f => out.push((c - 0xff61 + 0xa1) as u8),
        _ => {
            let Some(mut cell) = X0213.cell(c) else {
                return false;
            };
            if let Some(there) = cell.checked_sub(PLANE) {
                let row = (there / 94) as u8 + 1;
                let Some(at) = ROWS.iter().position(|&known| known == row) else {
                    return false;
                };
                cell = PLANE + at as u32 * 94 + there % 94;
            }
            out.extend(write_double(cell));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::charset::{Decoder, Encoder};

    /// Any bytes are read to their end, and what they give is written without a stop.
    #[test]
    fn damaged_text_comes_to_an_end() {
        const USED: &[u8] = b"\x1b$()*+AABBGHIJKLMQOPDNOFEE\x0e\x0f\x0e\x0f\n0!~\x8e\x8f";
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 32) as usize
        };
        for set in &EXTRAS {
            for _ in 0..400 {
                let text: Vec<u8> = (0..random() % 200)
                    .map(|_| match random() % 3 {
                        0 => USED[random() % USED.len()],
                        _ => random() as u8,
                    })
                    .collect();
                let mut decoder = Decoder::new(Charset::Extra(set));
                let mut encoder = Encoder::new(Charset::Extra(set));
                let (mut at, mut still, mut out) = (0, 0, Vec::new());
                while at < text.len() {
                    let (c, length) = match decoder.next(&text[at..]) {
                        Ok(found) => found,
                        Err(Error::Short) => break,
                        Err(Error::Invalid(length)) => (None, length.max(1)),
                    };
                    still = if length == 0 { still + 1 } else { 0 };
                    assert!(still < 4, "{set:?} stands still at {at} of {text:x?}");
                    at += length;
                    assert!(at <= text.len(), "{set:?} reads past the end of {text:x?}");
                    if let Some(c) = c {
                        encoder.push(c, &mut out);
                    }
                }
                encoder.finish(&mut out);
                assert!(out.len() < 100 + 40 * text.len());
            }
        }
    }
}
