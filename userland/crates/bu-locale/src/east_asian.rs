//! The character sets of Japan, China, Taiwan, Hong Kong, and Korea. korean.rs has two more.
//!
//! A set has a grid of cells, with a formula from bytes to a cell and back.
//! The grids are packed (see generate_east_asian.py, which names their
//! sources), and a set unpacks its own the first time that it is used.
//! The formulas are those of JIS X 0208, Shift_JIS (JIS X 0208 annex 1),
//! RFC 1468 (ISO-2022-JP), RFC 1922 (CN-GB, CN-Big5), RFC 1557 (EUC-KR),
//! CNS 11643, GB 18030, and the encoding standard of WHATWG.
use crate::charset::Error;
use std::sync::OnceLock;

const JIS_X_0208: &[u8] = include_bytes!("east_asian/jis0208.bin");
const JIS_X_0212: &[u8] = include_bytes!("east_asian/jis0212.bin");
const CP932: &[u8] = include_bytes!("east_asian/cp932.bin");
const GBK: &[u8] = include_bytes!("east_asian/gbk.bin");
const GB_18030: &[u8] = include_bytes!("east_asian/gb18030.bin");
const UHC: &[u8] = include_bytes!("east_asian/uhc.bin");
const BIG5: &[u8] = include_bytes!("east_asian/big5.bin");
const CP950: &[u8] = include_bytes!("east_asian/cp950.bin");
const HKSCS: &[u8] = include_bytes!("east_asian/hkscs.bin");
const CNS_11643: &[u8] = include_bytes!("east_asian/cns.bin");

/// The cells of 94 rows of 94 columns.
const PLANE: u32 = 94 * 94;
/// The cells of GB 18030 with two bytes. Those with four come after them.
const DOUBLE: u32 = 126 * 190;
/// Where the cells of three bytes start in EUC-JP-MS.
const THIRD: u32 = 2 * PLANE;
/// What a layer has where the ones below it do not count.
const REMOVED: u32 = 0xffff;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    ShiftJis,
    Cp932,
    EucJp,
    Iso2022Jp,
    Gb2312,
    Gbk,
    Gb18030,
    Big5,
    Hkscs,
    EucKr,
    Uhc,
    EucTw,
    EucJpMs,
}
use Shape::*;

pub struct Set {
    /// The names, the one of its character map first.
    pub names: &'static [&'static str],
    shape: Shape,
    /// Packed grids with the cell where each starts. A later one counts.
    layers: &'static [(u32, &'static [u8])],
    /// The first and last of cells whose characters are written in another way.
    unwritten: &'static [(u32, u32)],
    /// Characters that are written like another one, and the cell of that one.
    also: &'static [(char, u32)],
    grid: OnceLock<Grid>,
}
impl core::fmt::Debug for Set {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.names[0])
    }
}

struct Grid {
    /// The character of each cell, or zero.
    chars: Vec<u32>,
    /// One more than the cell of each character, or zero.
    cells: Vec<u32>,
}

const fn set(
    names: &'static [&'static str],
    shape: Shape,
    layers: &'static [(u32, &'static [u8])],
    unwritten: &'static [(u32, u32)],
    also: &'static [(char, u32)],
) -> Set {
    Set {
        names,
        shape,
        layers,
        unwritten,
        also,
        grid: OnceLock::new(),
    }
}

/// The names that `iconv -l` of Debian 13 lists, for each of SETS. They are apart
/// from it so that a program that only lists them has no grids.
pub const NAMES: [&[&str]; 13] = [
    &["SHIFT_JIS", "SHIFT-JIS", "SJIS", "MS_KANJI", "CSSHIFTJIS"],
    &[
        "WINDOWS-31J",
        "CP932",
        "MS932",
        "SJIS-OPEN",
        "SJIS-WIN",
        "CSWINDOWS31J",
    ],
    &[
        "EUC-JP",
        "EUCJP",
        "UJIS",
        "CSEUCPKDFMTJAPANESE",
        "OSF00030010",
    ],
    &["ISO-2022-JP", "ISO2022JP", "CSISO2022JP"],
    &["GB2312", "EUC-CN", "EUCCN", "CN-GB", "CSGB2312"],
    &["GBK", "CP936", "MS936", "WINDOWS-936", "GB13000"],
    &["GB18030"],
    &["BIG5", "BIG-5", "BIGFIVE", "BIG-FIVE", "CN-BIG5", "CP950"],
    &["BIG5-HKSCS", "BIG5HKSCS"],
    &["EUC-KR", "EUCKR", "CSEUCKR", "OSF0004000A"],
    &["CP949", "UHC", "MSCP949", "OSF100203B5"],
    &["EUC-TW", "EUCTW", "OSF0005000A"],
    &["EUC-JP-MS", "EUCJP-MS", "EUCJP-OPEN", "EUCJP-WIN"],
];

pub static SETS: [Set; 13] = [
    set(
        NAMES[0],
        ShiftJis,
        &[(0, JIS_X_0208)],
        &[],
        &[('\u{ffe0}', 80), ('\u{ffe1}', 81), ('\u{ffe2}', 137)],
    ),
    set(
        NAMES[1],
        Cp932,
        &[(0, JIS_X_0208), (0, CP932)],
        // Rows 13 and 115 have characters that are elsewhere too, and rows 89
        // to 92 have those of IBM a second time.
        &[
            (1207, 1209),
            (1212, 1214),
            (1217, 1219),
            (8272, 8647),
            (10726, 10736),
            (10740, 10743),
        ],
        // Microsoft reads another character in the cells of these.
        &[
            ('\u{a2}', 80),
            ('\u{a3}', 81),
            ('\u{ac}', 137),
            ('\u{2014}', 28),
            ('\u{2016}', 33),
            ('\u{2212}', 60),
            ('\u{301c}', 32),
        ],
    ),
    set(
        NAMES[2],
        EucJp,
        &[(0, JIS_X_0208), (PLANE, JIS_X_0212)],
        &[],
        &[],
    ),
    set(NAMES[3], Iso2022Jp, &[(0, JIS_X_0208)], &[], &[]),
    set(NAMES[4], Gb2312, &[(0, GBK)], &[], &[]),
    set(NAMES[5], Gbk, &[(0, GBK)], &[], &[]),
    set(NAMES[6], Gb18030, &[(0, GBK), (0, GB_18030)], &[], &[]),
    set(
        NAMES[7],
        Big5,
        &[(0, BIG5), (0, CP950)],
        // Two numbers and eight lines have two places each.
        &[
            (big5(0xa2cc), big5(0xa2cc)),
            (big5(0xa2ce), big5(0xa2ce)),
            (big5(0xf9e9), big5(0xf9eb)),
            (big5(0xf9f9), big5(0xf9fd)),
        ],
        &[],
    ),
    set(
        NAMES[8],
        Hkscs,
        &[(0, BIG5), (0, HKSCS)],
        &[(big5(0xa27e), big5(0xa2a7))],
        &[],
    ),
    set(
        NAMES[9],
        EucKr,
        &[(0, UHC)],
        &[],
        &[('\u{20a9}', 0x22 * 190 + 0x9b)],
    ),
    set(NAMES[10], Uhc, &[(0, UHC)], &[], &[]),
    set(
        NAMES[11],
        EucTw,
        &[(0, CNS_11643)],
        // Plane 1 has this one too.
        &[(2 * PLANE + 23, 2 * PLANE + 23)],
        &[],
    ),
    set(
        NAMES[12],
        EucJpMs,
        &[(0, JIS_X_0208), (0, CP932), (THIRD, JIS_X_0212)],
        // Those that row 13 has twice, and those that it has too.
        &[
            (1207, 1209),
            (1212, 1214),
            (1217, 1219),
            (THIRD + 116, THIRD + 116),
            (THIRD + 174, THIRD + 174),
            (THIRD + 7800, THIRD + 7809),
            (THIRD + 7812, THIRD + 7814),
        ],
        &[
            ('\u{a2}', 80),
            ('\u{a3}', 81),
            ('\u{a6}', THIRD + 128),
            ('\u{ac}', 137),
            ('\u{2014}', 28),
            ('\u{2016}', 33),
            ('\u{2212}', 60),
            ('\u{301c}', 32),
        ],
    ),
];

/// Where GB 18030 of 2005 and 2022 gave a character two bytes that had four,
/// its place there went to the private one that it replaced.
#[rustfmt::skip]
const SWAPPED: [(u16, u16); 19] = [
    (0x1e3f, 0xe7c7), (0x9fb4, 0xe81e), (0x9fb5, 0xe826), (0x9fb6, 0xe82b),
    (0x9fb7, 0xe82c), (0x9fb8, 0xe832), (0x9fb9, 0xe843), (0x9fba, 0xe854),
    (0x9fbb, 0xe864), (0xfe10, 0xe78d), (0xfe11, 0xe78f), (0xfe12, 0xe78e),
    (0xfe13, 0xe790), (0xfe14, 0xe791), (0xfe15, 0xe792), (0xfe16, 0xe793),
    (0xfe17, 0xe794), (0xfe18, 0xe795), (0xfe19, 0xe796),
];

/// The characters of two in the Hong Kong supplement: the bytes, the first
/// character, and the second.
const PAIRS: [([u8; 2], char, char); 4] = [
    ([0x88, 0x62], '\u{ca}', '\u{304}'),
    ([0x88, 0x64], '\u{ca}', '\u{30c}'),
    ([0x88, 0xa3], '\u{ea}', '\u{304}'),
    ([0x88, 0xa5], '\u{ea}', '\u{30c}'),
];

/// The character that begins the pair with these bytes, and the other one.
pub fn pair(bytes: &[u8; 2]) -> Option<(char, char)> {
    let found = PAIRS.iter().find(|pair| pair.0 == *bytes)?;
    Some((found.1, found.2))
}
/// The bytes of a pair.
pub fn paired(first: char, second: char) -> Option<[u8; 2]> {
    let found = |pair: &&([u8; 2], char, char)| (pair.1, pair.2) == (first, second);
    PAIRS.iter().find(found).map(|pair| pair.0)
}

const fn big5(code: u32) -> u32 {
    let (lead, trail) = (code >> 8, code & 0xff);
    (lead - 0x81) * 157 + trail - if trail < 0x7f { 0x40 } else { 0x62 }
}

/// The steps from cell to cell of a packed grid. A symbol of a Huffman code
/// (RFC 1951 section 3.2.2 describes the kind) has what the step is, and how
/// many bits its number has. The bits after the first follow it.
struct Steps<'a> {
    /// How many symbols have codes of each length, and the symbols in order.
    counts: [u16; 16],
    symbols: Vec<u8>,
    data: &'a [u8],
    at: usize,
    /// How many steps are left.
    left: u32,
}
impl<'a> Steps<'a> {
    fn new(packed: &'a [u8]) -> Self {
        let (length, rest) = packed.split_at(3);
        let (head, data) = rest.split_at(40);
        let sizes = head.iter().flat_map(|b| [b >> 4, b & 15]);
        let mut symbols: Vec<(u8, u8)> = sizes.zip(0..).filter(|s| s.0 != 0).collect();
        symbols.sort_unstable();
        let mut counts = [0; 16];
        for &(size, _) in &symbols {
            counts[usize::from(size)] += 1;
        }
        let symbols = symbols.into_iter().map(|s| s.1).collect();
        Self {
            counts,
            symbols,
            data,
            at: 0,
            left: length.iter().fold(0, |n, &b| n << 8 | u32::from(b)),
        }
    }
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.at / 8)?;
        self.at += 1;
        Some(u32::from(byte >> (7 - (self.at - 1) % 8) & 1))
    }
}
impl Iterator for Steps<'_> {
    type Item = (u8, u32);
    fn next(&mut self) -> Option<(u8, u32)> {
        self.left = self.left.checked_sub(1)?;
        let (mut code, mut first, mut index) = (0, 0, 0);
        for size in 1..16 {
            code |= self.bit()?;
            let count = u32::from(self.counts[size]);
            if code < first + count {
                let symbol = self.symbols[(index + code - first) as usize];
                let mut number = u32::from(symbol % 20 != 0);
                for _ in 1..symbol % 20 {
                    number = number << 1 | self.bit()?;
                }
                return Some((symbol / 20, number));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// Unpack a grid over the ones below it.
pub fn unpack(chars: &mut Vec<u32>, start: u32, packed: &[u8]) {
    let mut at = start as usize;
    let mut last = 0u32;
    for (kind, number) in Steps::new(packed) {
        let count = match kind {
            0 => {
                at += number as usize;
                continue;
            }
            1 => number,
            2 => {
                last = last.wrapping_add(number).wrapping_sub(1);
                1
            }
            _ => {
                last -= number + 1;
                1
            }
        };
        if chars.len() < at + count as usize {
            chars.resize(at + count as usize, 0);
        }
        for cell in &mut chars[at..at + count as usize] {
            last += 1;
            *cell = if last == REMOVED { 0 } else { last };
        }
        at += count as usize;
    }
}

impl Set {
    pub fn is_shifted(&self) -> bool {
        self.shape == Iso2022Jp
    }

    pub fn has_pairs(&self) -> bool {
        self.shape == Hkscs
    }

    /// The most bytes that a character has.
    pub fn max_bytes(&self) -> usize {
        match self.shape {
            EucJp | EucJpMs => 3,
            Gb18030 | EucTw => 4,
            _ => 2,
        }
    }

    fn grid(&self) -> &Grid {
        self.grid.get_or_init(|| {
            let mut chars = Vec::new();
            for &(start, packed) in self.layers {
                unpack(&mut chars, start, packed);
            }
            self.finish(&mut chars);
            let last = chars.iter().max().map_or(0, |&c| c as usize);
            let mut cells = vec![0; last + 1];
            for (&c, cell) in chars.iter().zip(0..) {
                let elsewhere = self.unwritten.iter().any(|r| (r.0..=r.1).contains(&cell));
                if c != 0 && !elsewhere {
                    cells[c as usize] = cell + 1;
                }
            }
            for &(c, cell) in self.also {
                cells[c as usize] = cell + 1;
            }
            Grid { chars, cells }
        })
    }

    /// What the packed grids do not say.
    fn finish(&self, chars: &mut Vec<u32>) {
        let mut keep = |is_in: fn(u32, u32) -> bool| {
            for (c, cell) in chars.iter_mut().zip(0..) {
                if !is_in(cell / 190, cell % 190) {
                    *c = 0;
                }
            }
        };
        match self.shape {
            Gb2312 => {
                // GBK added to three of the first rows.
                keep(|row, column| match (row, column) {
                    _ if column < 0x60 || !(0x20..0x77).contains(&row) => false,
                    (0x21, 0x60..0x70) | (0x25, 0x9f..) | (0x27, 0x7a..0x80) => false,
                    _ => true,
                });
                // GBK reads these two in another way.
                chars[0x20 * 190 + 0x63] = 0x30fb;
                chars[0x20 * 190 + 0x69] = 0x2015;
            }
            EucKr => {
                // The code table of 1987 with the two signs that KS X 1001
                // added in 1998, and the mark of 2002.
                keep(|row, column| row >= 0x20 && column >= 0x60);
                chars[0x21 * 190 + 0xa7] = 0x327e;
            }
            EucJpMs => {
                // The characters of IBM that no other row has come after JIS X 0212,
                // and then the private ones of both planes.
                let start = 114 * 94;
                let known = chars[THIRD as usize..].to_vec();
                let is_apart = |&(at, c): &(usize, u32)| match at {
                    0..28 => ![0, 0xffe2, 0xffe4, 0x2235].contains(&c),
                    _ => c != 0 && !known.contains(&c),
                };
                let ibm = chars[start..THIRD as usize].iter().copied().enumerate();
                let ibm: Vec<u32> = ibm.filter(is_apart).map(|(_, c)| c).collect();
                chars.resize(3 * PLANE as usize, 0);
                chars[PLANE as usize..THIRD as usize].fill(0);
                chars[THIRD as usize + 128] = 0xffe4;
                let at = THIRD as usize + 82 * 94 + 82;
                chars[at..at + ibm.len()].copy_from_slice(&ibm);
                for (plane, first) in [(0, 0xe000), (THIRD, 0xe3ac)] {
                    let start = plane as usize + 84 * 94;
                    chars[start..start + 940]
                        .iter_mut()
                        .zip(first..)
                        .for_each(|(cell, c)| *cell = c);
                }
            }
            Gb18030 => {
                let mut double = vec![false; 0x10000];
                for &c in chars.iter() {
                    double[c as usize] = true;
                }
                for (now, before) in SWAPPED {
                    double[usize::from(now)] = false;
                    double[usize::from(before)] = true;
                }
                // Those with four bytes are the others in their order.
                let others = (0x80..0x10000u32)
                    .filter(|c| !(0xd800..0xe000).contains(c) && !double[*c as usize])
                    .map(|c| {
                        let swap = SWAPPED.iter().find(|swap| u32::from(swap.0) == c);
                        swap.map_or(c, |swap| u32::from(swap.1))
                    });
                chars.extend(others);
            }
            _ => (),
        }
    }

    /// The character of a cell.
    pub fn read(&self, cell: u32) -> Option<char> {
        let c = *self.grid().chars.get(cell as usize)?;
        char::from_u32(c).filter(|&c| c != '\0')
    }

    /// The cell of a character.
    pub fn cell(&self, c: char) -> Option<u32> {
        self.grid().cells.get(c as usize)?.checked_sub(1)
    }

    /// The first character of the input and its length. An error has the bytes
    /// to pass over, which are as many as the reference passes over.
    pub fn decode(&self, input: &[u8]) -> Result<(char, usize), Error> {
        let first = *input.first().ok_or(Error::Short)?;
        let single = match (self.shape, first) {
            (ShiftJis, b'\\') => Some('\u{a5}'),
            (ShiftJis, b'~') => Some('\u{203e}'),
            (_, ..0x80) => Some(char::from(first)),
            (ShiftJis | Cp932, 0xa1..=0xdf) => char::from_u32(0xff61 - 0xa1 + u32::from(first)),
            (Gbk, 0x80) => Some('\u{20ac}'),
            (EucJp | EucJpMs, 0x80..=0x8d | 0x90..=0x9f)
            | (EucKr, 0x80..=0x9f)
            | (Big5 | Hkscs, 0x80) => Some(char::from(first)),
            _ => None,
        };
        if let Some(c) = single {
            return Ok((c, 1));
        }
        let is_lead = match self.shape {
            ShiftJis => matches!(first, 0x81..=0x9f | 0xe0..=0xea),
            Cp932 => matches!(first, 0x81..=0x9f | 0xe0..=0xfc),
            EucJp => matches!(first, 0x8e | 0x8f | 0xa0..=0xfe),
            EucJpMs => matches!(first, 0x8e | 0x8f | 0xa1..=0xfe),
            Gb2312 => matches!(first, 0x8e | 0x8f | 0xa1..=0xfe),
            Gbk | Gb18030 | Hkscs => matches!(first, 0x81..=0xfe),
            Big5 => matches!(first, 0xa1..=0xf9),
            EucKr => first >= 0xa1,
            Uhc => matches!(first, 0x81..=0xc8 | 0xca..=0xfd),
            EucTw => matches!(first, 0x8e | 0xa1..=0xfe),
            Iso2022Jp => false,
        };
        if !is_lead {
            return Err(Error::Invalid(1));
        }
        let second = *input.get(1).ok_or(Error::Short)?;
        let (row, column) = (u32::from(first), u32::from(second));
        let double = match (self.shape, second) {
            (ShiftJis | Cp932, 0x40..=0x7e | 0x80..=0xfc) => {
                let row = row - if row < 0xa0 { 0x81 } else { 0xc1 };
                Some(row * 188 + column - 0x40 - u32::from(column > 0x7f))
            }
            (EucJp | EucJpMs, 0xa1..=0xdf) if first == 0x8e => {
                let kana = char::from_u32(0xff61 - 0xa1 + column);
                return kana.map(|c| (c, 2)).ok_or(Error::Invalid(1));
            }
            // Where the kana end, Microsoft's set has something without a character.
            (EucJpMs, 0xe0..) if first == 0x8e => return Ok((char::REPLACEMENT_CHARACTER, 2)),
            (EucJp | EucJpMs | EucTw, 0xa1..=0xfe) if first >= 0xa1 => {
                Some((row - 0xa1) * 94 + column - 0xa1)
            }
            (EucJp, 0xa1..=0xfe) | (EucJpMs, 0xa1..) if first == 0x8f => return self.third(input),
            (EucTw, 0xa1..=0xb0) if first == 0x8e => return self.plane(input),
            (Gb18030, b'0'..=b'9') => return self.four(input),
            (Gb2312, 0xa1..=0xfe) | (Gbk | Gb18030, 0x40..=0x7e | 0x80..=0xfe) if first > 0x80 => {
                Some((row - 0x81) * 190 + column - 0x40 - u32::from(column > 0x7f))
            }
            (EucKr, 0xa1..=0xfe) | (Uhc, 0x41..=0xfe) => Some((row - 0x81) * 190 + column - 0x41),
            (Big5 | Hkscs, 0x40..=0x7e | 0xa1..=0xfe) => Some(big5(row << 8 | column)),
            _ => None,
        };
        if let Some(c) = double.and_then(|cell| self.read(cell)) {
            return Ok((c, 2));
        }
        Err(Error::Invalid(match (self.shape, double) {
            (EucJp | Hkscs, _) => 1,
            (Gbk, _) if first == 0xfe && second > 0xa0 => 1,
            (EucKr | Gb18030, _) => 2,
            (Uhc, _) if second < 0xa1 && second != 0x80 => 1,
            // The parts of code page 932 where nothing is.
            (Cp932, _)
                if matches!(
                    (first, second),
                    (0x84, 0xbf..)
                        | (0x85 | 0x86 | 0xeb | 0xec | 0xef, _)
                        | (0x87, 0x9d..)
                        | (0x88, ..0x9f)
                        | (0xea, 0xa5..)
                        | (0xfc, 0x4c..)
                ) =>
            {
                1
            }
            (_, Some(_)) => 2,
            (ShiftJis | Gbk, None) if second >= 0x7f => 2,
            _ => 1,
        }))
    }

    /// Three bytes of EUC-JP, for JIS X 0212.
    fn third(&self, input: &[u8]) -> Result<(char, usize), Error> {
        // The rows that it has are from 2 to 77.
        let (plane, length) = match self.shape {
            EucJpMs => (THIRD, 3),
            _ if !(0xa2..=0xed).contains(&input[1]) => return Err(Error::Invalid(1)),
            _ => (PLANE, 1),
        };
        let third = *input.get(2).ok_or(Error::Short)?;
        let row = u32::from(input[1] - 0xa1);
        (0xa1..=0xfe)
            .contains(&third)
            .then(|| self.read(plane + row * 94 + u32::from(third - 0xa1)))
            .flatten()
            .map(|c| (c, 3))
            .ok_or(Error::Invalid(length))
    }

    /// Four bytes of EUC-TW, with the number of a plane.
    fn plane(&self, input: &[u8]) -> Result<(char, usize), Error> {
        let [_, plane, row, column] = *input.first_chunk().ok_or(Error::Short)?;
        let plane = match plane {
            0xa1..=0xa7 => u32::from(plane - 0xa1),
            0xaf => 7,
            _ => return Err(Error::Invalid(1)),
        };
        let is_code = row.min(column) >= 0xa1 && row.max(column) != 0xff;
        is_code
            .then(|| {
                let (row, column) = (u32::from(row - 0xa1), u32::from(column - 0xa1));
                self.read(plane * PLANE + row * 94 + column)
            })
            .flatten()
            .map(|c| (c, 4))
            .ok_or(Error::Invalid(1))
    }

    /// Four bytes of GB 18030. The characters after U+FFFF start at 90308130.
    fn four(&self, input: &[u8]) -> Result<(char, usize), Error> {
        let [first, second, third, fourth] = *input.first_chunk().ok_or(Error::Short)?;
        if !(0x81..=0xfe).contains(&third) {
            return Err(Error::Invalid(3));
        }
        if !fourth.is_ascii_digit() {
            return Err(Error::Invalid(4));
        }
        let [a, b, c, d] =
            [first - 0x81, second - b'0', third - 0x81, fourth - b'0'].map(u32::from);
        let at = ((a * 10 + b) * 126 + c) * 10 + d;
        let found = match at.checked_sub(189_000) {
            Some(at) => char::from_u32(0x10000 + at),
            None => self.read(DOUBLE + at),
        };
        found.map(|c| (c, 4)).ok_or(Error::Invalid(4))
    }

    /// The bytes of a character.
    pub fn encode(&self, c: char) -> Option<([u8; 4], usize)> {
        let code = u32::from(c);
        let byte = |b: u32| Some(([b as u8, 0, 0, 0], 1));
        match (self.shape, code) {
            (_, ..0x80) => return byte(code),
            (ShiftJis | Cp932 | EucJp | EucJpMs, 0xa5) => return byte(0x5c),
            (ShiftJis | Cp932 | EucJp | EucJpMs, 0x203e) => return byte(0x7e),
            (ShiftJis | Cp932, 0xff61..=0xff9f) => return byte(code - 0xff61 + 0xa1),
            (EucJp | EucJpMs, 0xff61..=0xff9f) => {
                return Some(([0x8e, (code - 0xff61 + 0xa1) as u8, 0, 0], 2))
            }
            (Gbk, 0x20ac) => return byte(0x80),
            (EucJp | EucJpMs, 0x80..=0x8d | 0x90..=0x9f)
            | (EucKr, 0x80..=0x9f)
            | (Big5 | Hkscs, 0x80) => return byte(code),
            (Gb18030, 0x10000..) => return Some((four(code - 0x10000 + 189_000), 4)),
            _ => (),
        }
        let cell = self.cell(c)?;
        let double = |lead: u32, trail: u32| ([lead as u8, trail as u8, 0, 0], 2);
        let (plane, row, column) = (cell / PLANE, cell / 94 % 94 + 0xa1, cell % 94 + 0xa1);
        Some(match self.shape {
            ShiftJis | Cp932 => {
                let (row, column) = (cell / 188, cell % 188);
                let lead = row + if row < 31 { 0x81 } else { 0xc1 };
                double(lead, column + 0x40 + u32::from(column >= 0x3f))
            }
            EucJp | EucJpMs if plane > 0 => ([0x8f, row as u8, column as u8, 0], 3),
            EucTw if plane > 0 => {
                let plane = if plane == 7 { 0xaf } else { 0xa1 + plane };
                ([0x8e, plane as u8, row as u8, column as u8], 4)
            }
            EucJp | EucJpMs | EucTw => double(row, column),
            Iso2022Jp => double(row - 0x80, column - 0x80),
            Gb18030 if cell >= DOUBLE => (four(cell - DOUBLE), 4),
            Gb2312 | Gbk | Gb18030 => {
                let column = cell % 190;
                double(cell / 190 + 0x81, column + 0x40 + u32::from(column >= 0x3f))
            }
            Big5 | Hkscs => {
                let column = cell % 157;
                double(
                    cell / 157 + 0x81,
                    column + if column < 0x3f { 0x40 } else { 0x62 },
                )
            }
            EucKr | Uhc => double(cell / 190 + 0x81, cell % 190 + 0x41),
        })
    }
}

fn four(at: u32) -> [u8; 4] {
    [
        (at / 12600) as u8 + 0x81,
        (at / 1260 % 10) as u8 + b'0',
        (at / 10 % 126) as u8 + 0x81,
        (at % 10) as u8 + b'0',
    ]
}
