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

/// Rows of four bytes: the number of a set, a byte, and a character that is written as that
/// byte, though it reads as another one, or though another one reads as it too.
const WRITTEN: &[u8] = include_bytes!("single_byte/written.bin");

/// The sets in which an accent comes before its letter, as in ISO 6937 and ITU-T T.51.
const ACCENTED: [&str; 4] = ["ANSI_X3.110-1983", "ISO-IR-90", "ISO_6937", "T.61-8BIT"];

/// For each accent, the letters that it goes with, and what they are with it. With a space
/// it is a character of its own.
const ACCENTS: [(u8, &str); 13] = [
    (0xc1, "AÀEÈIÌOÒUÙaàeèiìoòuù"),
    (0xc2, " ´AÁCĆEÉIÍLĹNŃOÓRŔSŚUÚYÝZŹaácćeéiílĺnńoórŕsśuúyýzź"),
    (0xc3, "AÂCĈEÊGĜHĤIÎJĴOÔSŜUÛWŴYŶaâcĉeêgĝhĥiîjĵoôsŝuûwŵyŷ"),
    (0xc4, "AÃIĨNÑOÕUŨaãiĩnñoõuũ"),
    (0xc5, " ¯AĀEĒIĪOŌUŪaāeēiīoōuū"),
    (0xc6, " ˘AĂGĞUŬaăgğuŭ"),
    (0xc7, " ˙CĊEĖGĠIİZŻcċeėgġzż"),
    (0xc8, " ¨AÄEËIÏOÖUÜYŸaäeëiïoöuüyÿ"),
    (0xca, " ˚AÅUŮaåuů"),
    (0xcb, " ¸CÇGĢKĶLĻNŅRŖSŞTŢcçgģkķlļnņrŗsştţ"),
    (0xcd, " ˝OŐUŰoőuű"),
    (0xce, " ˛AĄEĘIĮUŲaąeęiįuų"),
    (0xcf, " ˇCČDĎEĚLĽNŇRŘSŠTŤZŽcčdďeělľnňrřsštťzž"),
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
    static FIRST: OnceLock<Vec<&'static str>> = OnceLock::new();
    let first = FIRST.get_or_init(|| names().filter_map(|mut names| names.next()).collect());
    first.get(usize::from(set)).copied().unwrap_or_default()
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
    // Most text is in ASCII, and most sets have that where it is. Only the number sign is
    // written as another byte though its own reads as it, in ISO 6937-2.
    if let Some(own) = u8::try_from(c).ok().filter(has).filter(|&own| own != b'#') {
        return Some(own);
    }
    let [low, high] = u16::try_from(u32::from(c)).ok()?.to_le_bytes();
    let mut rows = WRITTEN.chunks_exact(4);
    let row = rows.find(|row| row[0] == set && row[2..] == [low, high]);
    row.map(|row| row[1]).or_else(|| (0..=255).find(has))
}

/// The letters that an accent goes with, each with what it is then.
fn accented(letters: &str) -> impl Iterator<Item = [char; 2]> + '_ {
    let mut chars = letters.chars();
    std::iter::from_fn(move || Some([chars.next()?, chars.next()?]))
}

/// Whether an accent and its letter are two bytes of a set.
pub fn has_accents(set: u8) -> bool {
    ACCENTED.contains(&name(set))
}

/// Whether a byte is an accent, though two of them go with no letter.
pub fn is_accent(set: u8, byte: u8) -> bool {
    (0xc1..0xd0).contains(&byte) && has_accents(set)
}

/// The character of an accent and the letter after it.
pub fn read_accented(set: u8, accent: u8, letter: u8) -> Option<char> {
    // Only the older standard has this. A tilde that is written has its own byte.
    if (name(set), accent, letter) == ("ISO-IR-90", 0xc4, b' ') {
        return Some('~');
    }
    let (_, letters) = ACCENTS.iter().find(|row| row.0 == accent)?;
    let mut rows = accented(letters);
    rows.find(|row| row[0] == char::from(letter))
        .map(|row| row[1])
}

pub fn write_accented(set: u8, c: char) -> Option<[u8; 2]> {
    if !has_accents(set) {
        return None;
    }
    ACCENTS.iter().find_map(|&(accent, letters)| {
        let letter = accented(letters).find(|row| row[1] == c)?[0];
        Some([accent, letter as u8])
    })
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
