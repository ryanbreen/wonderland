//! The character sets of one byte that single_byte.tsv lists, and the characters that
//! two others stand for. generate_single_byte.py makes the files and says what they hold.
use super::east_asian::unpack;
use std::sync::OnceLock;

/// A line for each packed set, in their order, and after an empty one those for the sets
/// that are elsewhere in this crate.
const NAMES: &str = include_str!("single_byte/names.txt");
const SETS: &[u8] = include_bytes!("single_byte/sets.bin");
const COMPOSED: &[u8] = include_bytes!("single_byte/composed.bin");

/// How many sets are packed.
const COUNT: usize = {
    let mut lines = 0;
    let mut at = 0;
    while NAMES.as_bytes()[at] != b'\n' || NAMES.as_bytes()[at + 1] != b'\n' {
        lines += (NAMES.as_bytes()[at] == b'\n') as usize;
        at += 1;
    }
    lines + 1
};

/// Characters that are written as a byte that is another one, or their second one.
#[rustfmt::skip]
const ALSO: &[(char, u8, &str)] = &[
    ('\u{203e}', 0xbc, "CP1122 CP1140 CP1141 CP1142 CP1143 CP1144 CP1145 CP1147 CP1148 CP1149 CP1157 IBM1164"),
    ('\u{203e}', 0xa1, "CP1146"),
    ('\u{203e}', 0xaf, "IBM1163"),
    ('\u{d0}', 0xd0, "IBM1163"),
    ('\u{d0}', 0xac, "CP1153 IBM1164"),
    ('\u{e48}', 0xed, "IBM1160 CP9030"),
    ('\u{e49}', 0xee, "IBM1160 CP9030"),
    ('\u{e4a}', 0xef, "IBM1160 CP9030"),
    ('\u{b7}', 0xb7, "CP4909"),
    ('\u{3d5}', 0xf6, "CP4909"),
    ('\u{b7}', 0xdd, "CP4971"),
    ('\u{3d5}', 0xbd, "CP4971"),
];

/// The names of each set, the first one that of its character map.
pub fn names() -> impl Iterator<Item = impl Iterator<Item = &'static str>> {
    let lines = NAMES.lines().filter(|line| !line.is_empty());
    lines.map(|line| line.trim_start_matches('!').split(' '))
}

/// The number of a packed set, and the first name, from one of its names.
pub fn find(is_name: impl Fn(&str) -> bool) -> Option<(Option<u8>, &'static str)> {
    let mut lines = names().map(Iterator::collect::<Vec<_>>).zip(0..);
    let (names, at) = lines.find(|(names, _)| names.iter().any(|name| is_name(name)))?;
    let set = (usize::from(at) < COUNT).then_some(at);
    Some((set, names[0]))
}

pub fn name(set: u8) -> &'static str {
    names()
        .nth(set.into())
        .and_then(|mut names| names.next())
        .unwrap_or_default()
}

/// Whether the printable characters of ASCII have their own bytes in all sets of a name.
pub fn has_ascii(name: &str) -> bool {
    let mut others = NAMES.lines().filter_map(|line| line.strip_prefix('!'));
    !others.any(|line| line.split(' ').next() == Some(name))
}

/// For each byte one cell of each set, with one more than the character, or zero.
fn cells() -> &'static [u32] {
    static CELLS: OnceLock<Vec<u32>> = OnceLock::new();
    CELLS.get_or_init(|| {
        let mut cells = Vec::new();
        unpack(&mut cells, 0, SETS);
        cells.resize(256 * COUNT, 0);
        cells
    })
}

pub fn read(set: u8, byte: u8) -> Option<char> {
    let cell = cells()[usize::from(byte) * COUNT + usize::from(set)];
    char::from_u32(cell.checked_sub(1)?)
}

pub fn write(set: u8, c: char) -> Option<u8> {
    let has = |byte: &u8| read(set, *byte) == Some(c);
    // Most text is in ASCII, and most sets have that where it is.
    if let Some(own) = u8::try_from(c).ok().filter(has) {
        return Some(own);
    }
    let mut rows = ALSO.iter().filter(|row| row.0 == c);
    let row = rows.find(|row| row.2.split(' ').any(|known| known == name(set)));
    row.map(|row| row.1).or_else(|| (0..=255).find(has))
}

/// A letter, a mark, and the character that both stand for.
fn composed() -> impl Iterator<Item = [char; 3]> {
    COMPOSED.chunks_exact(6).map(|row| {
        std::array::from_fn(|i| {
            let number = u16::from_le_bytes([row[2 * i], row[2 * i + 1]]);
            char::from_u32(number.into()).unwrap_or_default()
        })
    })
}
pub fn compose(letter: char, mark: char) -> Option<char> {
    composed()
        .find(|row| row[..2] == [letter, mark])
        .map(|row| row[2])
}
/// Whether a mark can follow a character to make another one.
pub fn is_letter(c: char) -> bool {
    composed().any(|row| row[0] == c)
}
/// The letters and marks that stand for a character.
pub fn decompose(c: char) -> impl Iterator<Item = [char; 2]> {
    composed()
        .filter(move |row| row[2] == c)
        .map(|row| [row[0], row[1]])
}
