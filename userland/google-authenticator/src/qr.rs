//! A picture of some bytes that a phone reads: a QR code by ISO/IEC 18004, in the mode for bytes,
//! and with the level M, which survives damage to about a seventh of it.

/// For each version, the bytes of repair in a block, and how many blocks there are.
const REPAIR: [usize; 40] = [
    10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    28, 28, 28, 28,
];
const BLOCKS: [usize; 40] =
    [1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49];

/// The squares, row by row. True is a dark one.
pub struct Picture {
    pub size: usize,
    dark: Vec<bool>,
    /// The squares that are the same whatever the text is.
    fixed: Vec<bool>,
}

/// The middles of the small marks, on each axis.
fn marks(version: usize) -> Vec<usize> {
    if version == 1 {
        return Vec::new();
    }
    let count = version / 7 + 2;
    // The one that the rule does not fit.
    let step = if version == 32 { 26 } else { (version * 4 + count * 2 + 1) / (count * 2 - 2) * 2 };
    let last = version * 4 + 10;
    let mut all: Vec<usize> = (0..count - 1).map(|at| last - at * step).chain([6]).collect();
    all.reverse();
    all
}
/// How many bytes a version has room for, with those of the repair.
fn room(version: usize) -> usize {
    let size = version * 4 + 17;
    let marks = marks(version).len();
    let small = if marks == 0 { 0 } else { (marks * marks - 3) * 25 - (marks - 2) * 10 };
    let words = if version < 7 { 0 } else { 36 };
    // Three large marks with their edges, the two lines of the clock, and the words of the format.
    (size * size - 3 * 64 - 2 * (size - 16) - small - 31 - words) / 8
}

/// The product of two numbers of the field of 256 that the repair is reckoned in.
fn times(a: u8, b: u8) -> u8 {
    (0..8).rev().fold(0, |all, bit| (all << 1) ^ ((all >> 7) * 0x1d) ^ ((b >> bit & 1) * a))
}
/// The bytes of repair for a block.
fn repair(block: &[u8], count: usize) -> Vec<u8> {
    let mut divisor = vec![0; count];
    divisor[count - 1] = 1;
    let mut root = 1;
    for _ in 0..count {
        for at in 0..count {
            divisor[at] = times(divisor[at], root) ^ divisor.get(at + 1).copied().unwrap_or(0);
        }
        root = times(root, 2);
    }
    let mut rest = vec![0; count];
    for byte in block {
        let factor = byte ^ rest.remove(0);
        rest.push(0);
        for (one, by) in rest.iter_mut().zip(&divisor) {
            *one ^= times(*by, factor);
        }
    }
    rest
}
/// Bits with those that find an error behind them.
fn checked(value: u32, length: u32, divisor: u32) -> u32 {
    let mut rest = value;
    for _ in 0..length {
        rest = rest << 1 ^ (rest >> (length - 1)) * divisor;
    }
    value << length | rest
}

/// The bytes of the picture, with the repair, in the order in which they are drawn.
fn bytes(text: &[u8], version: usize) -> Vec<u8> {
    let (blocks, repairs) = (BLOCKS[version - 1], REPAIR[version - 1]);
    let all = room(version);
    let own = all - blocks * repairs;
    let length = if version < 10 { 8 } else { 16 };
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |value: usize, count: usize| bits.extend((0..count).rev().map(|bit| value >> bit & 1 == 1));
    put(4, 4);
    put(text.len(), length);
    text.iter().for_each(|&byte| put(byte.into(), 8));
    bits.resize((bits.len() + 4).min(own * 8), false);
    bits.resize(bits.len().next_multiple_of(8), false);
    let mut data: Vec<u8> = bits.chunks(8).map(|byte| byte.iter().fold(0, |all, &bit| all << 1 | u8::from(bit))).collect();
    let filled = data.len();
    data.extend((filled..own).map(|at| if (at - filled).is_multiple_of(2) { 0xec } else { 0x11 }));
    // The last blocks have a byte more than the first ones.
    let short = blocks - own % blocks;
    let mut at = 0;
    let parts: Vec<(&[u8], Vec<u8>)> = (0..blocks).map(|block| {
        let part = &data[at..at + own / blocks + usize::from(block >= short)];
        at += part.len();
        (part, repair(part, repairs))
    }).collect();
    let first = (0..=own / blocks).flat_map(|at| parts.iter().filter_map(move |(part, _)| part.get(at)));
    let rest = (0..repairs).flat_map(|at| parts.iter().map(move |(_, repair)| &repair[at]));
    first.chain(rest).copied().collect()
}

impl Picture {
    /// The smallest picture of a text, or nothing if it is too long for one.
    pub fn new(text: &[u8]) -> Option<Self> {
        let fits = |version: &usize| {
            let own = room(*version) - BLOCKS[version - 1] * REPAIR[version - 1];
            text.len() + if *version < 10 { 2 } else { 3 } <= own
        };
        let version = (1..=40).find(fits)?;
        let size = version * 4 + 17;
        let mut base = Self { size, dark: vec![false; size * size], fixed: vec![false; size * size] };
        base.draw_marks(version);
        base.draw_format(0);
        base.draw_bytes(&bytes(text, version));
        // The mask that leaves the fewest patterns that could confuse a reader.
        (0..8).map(|mask| base.masked(mask)).min_by_key(Self::penalty)
    }
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.dark[y * self.size + x]
    }
    fn fix(&mut self, x: usize, y: usize, dark: bool) {
        (self.dark[y * self.size + x], self.fixed[y * self.size + x]) = (dark, true);
    }

    fn draw_marks(&mut self, version: usize) {
        let size = self.size;
        for at in 0..size {
            self.fix(6, at, at.is_multiple_of(2));
            self.fix(at, 6, at.is_multiple_of(2));
        }
        for (middle_x, middle_y) in [(3, 3), (size - 4, 3), (3, size - 4)] {
            for (x, y) in (0..size).flat_map(|x| (0..size).map(move |y| (x, y))) {
                let far = x.abs_diff(middle_x).max(y.abs_diff(middle_y));
                if far <= 4 {
                    self.fix(x, y, far != 2 && far != 4);
                }
            }
        }
        let middles = marks(version);
        for (&middle_x, &middle_y) in middles.iter().flat_map(|x| middles.iter().map(move |y| (x, y))) {
            // Three corners have a large mark.
            if [(6, 6), (6, size - 7), (size - 7, 6)].contains(&(middle_x, middle_y)) {
                continue;
            }
            for (x, y) in (0..5).flat_map(|x| (0..5).map(move |y| (x, y))) {
                self.fix(middle_x + x - 2, middle_y + y - 2, x.abs_diff(2usize).max(y.abs_diff(2)) != 1);
            }
        }
        if version >= 7 {
            let bits = checked(version as u32, 12, 0x1f25);
            for at in 0..18 {
                let (far, near) = (size - 11 + at % 3, at / 3);
                self.fix(far, near, bits >> at & 1 == 1);
                self.fix(near, far, bits >> at & 1 == 1);
            }
        }
    }
    /// The level and the mask, twice.
    fn draw_format(&mut self, mask: u32) {
        // The level M is 0.
        let bits = checked(mask, 10, 0x537) ^ 0x5412;
        let size = self.size;
        for at in 0..15 {
            let dark = bits >> at & 1 == 1;
            let near = [0, 1, 2, 3, 4, 5, 7, 8][at.min(7)];
            match at {
                0..=7 => self.fix(8, near, dark),
                8 => self.fix(7, 8, dark),
                _ => self.fix(14 - at, 8, dark),
            }
            match at {
                0..=7 => self.fix(size - 1 - at, 8, dark),
                _ => self.fix(8, size - 15 + at, dark),
            }
        }
        self.fix(8, size - 8, true);
    }
    /// Up and down in columns of two, from the right.
    fn draw_bytes(&mut self, bytes: &[u8]) {
        let size = self.size;
        let mut bits = bytes.iter().flat_map(|byte| (0..8).rev().map(move |bit| byte >> bit & 1 == 1));
        let pairs = (0..size - 1).step_by(2).map(|back| size - 1 - back).map(|right| if right <= 6 { right - 1 } else { right });
        for (pair, right) in pairs.enumerate() {
            for down in 0..size {
                let y = if pair.is_multiple_of(2) { size - 1 - down } else { down };
                for x in [right, right - 1] {
                    let at = y * size + x;
                    if !self.fixed[at] {
                        self.dark[at] = bits.next().unwrap_or(false);
                    }
                }
            }
        }
    }
    fn masked(&self, mask: u32) -> Self {
        let mut new = Self { size: self.size, dark: self.dark.clone(), fixed: self.fixed.clone() };
        for (y, x) in (0..self.size).flat_map(|y| (0..self.size).map(move |x| (y, x))) {
            let turns = match mask {
                0 => (x + y) % 2,
                1 => y % 2,
                2 => x % 3,
                3 => (x + y) % 3,
                4 => (x / 3 + y / 2) % 2,
                5 => x * y % 2 + x * y % 3,
                6 => (x * y % 2 + x * y % 3) % 2,
                _ => ((x + y) % 2 + x * y % 3) % 2,
            } == 0;
            let at = y * self.size + x;
            new.dark[at] ^= turns && !self.fixed[at];
        }
        new.draw_format(mask);
        new
    }
    /// Long runs, blocks, forms that look like a large mark, and too much of one color.
    fn penalty(&self) -> usize {
        let size = self.size;
        let mut all = 0;
        for line in 0..size * 2 {
            let one = |at: usize| if line < size { self.is_dark(at, line) } else { self.is_dark(line - size, at) };
            let row: Vec<bool> = (0..size).map(one).collect();
            all += row.chunk_by(|a, b| a == b).filter(|run| run.len() >= 5).map(|run| run.len() - 2).sum::<usize>();
            const MARK: [bool; 11] = [true, false, true, true, true, false, true, false, false, false, false];
            all += row.windows(11).filter(|part| **part == MARK || part.iter().rev().eq(&MARK)).count() * 40;
        }
        for (x, y) in (0..size - 1).flat_map(|x| (0..size - 1).map(move |y| (x, y))) {
            let own = self.is_dark(x, y);
            all += if [(1, 0), (0, 1), (1, 1)].iter().all(|(dx, dy)| self.is_dark(x + dx, y + dy) == own) { 3 } else { 0 };
        }
        let dark = self.dark.iter().filter(|dark| **dark).count();
        all + (dark * 20).abs_diff(size * size * 10) / (size * size) * 10
    }

    /// The picture for a terminal, with half blocks of Unicode, or with two spaces for a square.
    pub fn draw(&self, is_utf8: bool) -> String {
        // Around it there has to be a light edge, and black is always on white.
        let (edge, around) = (4, |at: usize| at.wrapping_sub(4));
        let mut out = String::new();
        let whole = 0..self.size + edge * 2;
        for y in whole.clone().step_by(if is_utf8 { 2 } else { 1 }) {
            if is_utf8 {
                out.push_str("\x1b[30;47m");
                for x in whole.clone() {
                    // An odd size leaves half a line below the edge, which is light too.
                    out.push(match (self.is_dark(around(x), around(y)), self.is_dark(around(x), around(y + 1))) {
                        (true, true) => '\u{2588}',
                        (true, false) => '\u{2580}',
                        (false, true) => '\u{2584}',
                        (false, false) => ' ',
                    });
                }
            } else {
                for x in whole.clone() {
                    out.push_str(if self.is_dark(around(x), around(y)) { "\x1b[40m  " } else { "\x1b[47m  " });
                }
            }
            out.push_str("\x1b[0m\n");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_the_standard() {
        // ISO/IEC 18004, table 1: the bytes of each version, and annex E: where the small marks are.
        assert_eq!([1, 2, 7, 10, 21, 32, 40].map(room), [26, 44, 196, 346, 1156, 2465, 3706]);
        assert_eq!((marks(2), marks(7), marks(32), marks(40)), (vec![6, 18], vec![6, 22, 38], vec![6, 34, 60, 86, 112, 138], vec![6, 30, 58, 86, 114, 142, 170]));
        // Annex I: the bytes of "01234567" and their repair, for 1-M.
        let own = [0x10, 0x20, 0x0c, 0x56, 0x61, 0x80, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11];
        assert_eq!(repair(&own, 10), [0xa5, 0x24, 0xd4, 0xc1, 0xed, 0x36, 0xc7, 0x87, 0x2c, 0x55]);
        assert_eq!((checked(5, 10, 0x537) ^ 0x5412, checked(7, 12, 0x1f25)), (0x40ce, 0x7c94));
    }

    #[test]
    fn every_length_has_a_picture_or_none() {
        for length in [0, 1, 14, 15, 100, 2331] {
            let picture = Picture::new(&vec![b'a'; length]).unwrap();
            assert_eq!(picture.size % 4, 1, "{length}");
        }
        assert!(Picture::new(&[b'a'; 2332]).is_none());
    }
}
