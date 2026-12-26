//! What each pass writes, and in what order. With four passes or more, the original puts
//! fixed patterns between its random passes. The patterns, how many passes are random, and
//! where those stand were read off what GNU coreutils 9.7 says with -v, and writes, for 1 to
//! 200 passes.
use bu_cipher::chacha::chacha20_xor;
use std::io;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pass {
    Random,
    /// These three bytes over and over, from the start of the file.
    Fixed([u8; 3]),
    /// The same, with the first bit of each 512 bytes turned over.
    Turned([u8; 3]),
}
use Pass::{Fixed, Random, Turned};

/// A repeated run of these makes the passes, in another order: a number of random ones, or
/// patterns, of which a random part is taken when there is no room for all.
enum Step {
    Randoms(u64),
    Patterns(&'static [Pass]),
}

/// Two passes of the same nibble, such as 0x5 for 555555.
const fn nibble(n: u8) -> Pass {
    Fixed([n * 17; 3])
}
const fn turned(n: u8) -> Pass {
    Turned([n * 17; 3])
}
/// Each run of three bits that is not all alike, one after the other.
const TRIPLES: [[u8; 3]; 6] = [
    [0x24, 0x92, 0x49],
    [0x49, 0x24, 0x92],
    [0x6d, 0xb6, 0xdb],
    [0x92, 0x49, 0x24],
    [0xb6, 0xdb, 0x6d],
    [0xdb, 0x6d, 0xb6],
];
const CYCLE: [Step; 10] = [
    Step::Randoms(2),
    Step::Patterns(&[nibble(0), nibble(0xf)]),
    Step::Patterns(&[nibble(5), nibble(0xa)]),
    Step::Randoms(1),
    Step::Patterns(&[
        Fixed(TRIPLES[0]),
        Fixed(TRIPLES[1]),
        Fixed(TRIPLES[2]),
        Fixed(TRIPLES[3]),
        Fixed(TRIPLES[4]),
        Fixed(TRIPLES[5]),
    ]),
    Step::Patterns(&[
        nibble(1),
        nibble(2),
        nibble(3),
        nibble(4),
        nibble(6),
        nibble(7),
        nibble(8),
        nibble(9),
        nibble(0xb),
        nibble(0xc),
        nibble(0xd),
        nibble(0xe),
    ]),
    Step::Randoms(1),
    Step::Patterns(&[
        turned(0),
        turned(0xf),
        Turned(TRIPLES[0]),
        Turned(TRIPLES[1]),
        Turned(TRIPLES[2]),
        Turned(TRIPLES[3]),
        Turned(TRIPLES[4]),
        Turned(TRIPLES[5]),
    ]),
    Step::Patterns(&[
        turned(1),
        turned(2),
        turned(3),
        turned(4),
        turned(5),
        turned(6),
        turned(7),
        turned(8),
        turned(9),
        turned(0xa),
        turned(0xb),
        turned(0xc),
        turned(0xd),
        turned(0xe),
    ]),
    Step::Randoms(1),
];

/// Bytes that no one can guess, from one key of the system's.
pub struct Stream {
    key: [u8; 32],
    used: u64,
}
impl Stream {
    pub fn new() -> io::Result<Self> {
        let key = bu_cipher::random()?;
        Ok(Self { key, used: 0 })
    }
    /// Make the bytes in `buf` random, whatever they were.
    pub fn fill(&mut self, buf: &mut [u8]) {
        let mut nonce = [0; 12];
        nonce[..8].copy_from_slice(&self.used.to_le_bytes());
        self.used += 1;
        chacha20_xor(&self.key, 0, &nonce, buf);
    }
    fn below(&mut self, limit: usize) -> usize {
        let limit = limit as u64;
        loop {
            let mut word = [0; 8];
            self.fill(&mut word);
            let word = u64::from_le_bytes(word);
            // The numbers above the last whole multiple would favor the small ones.
            if word < u64::MAX - u64::MAX % limit {
                return (word % limit) as usize;
            }
        }
    }
    /// Put `count` items, chosen from all in a random order, at the start.
    fn choose<T>(&mut self, items: &mut [T], count: usize) {
        for i in 0..count {
            let other = i + self.below(items.len() - i);
            items.swap(i, other);
        }
    }
}

/// The passes for -n `count`. `None` is more than memory holds.
pub fn plan(count: u64, stream: &mut Stream) -> Option<Vec<Pass>> {
    let total = usize::try_from(count).ok()?;
    let mut passes = Vec::new();
    passes.try_reserve_exact(total).ok()?;
    let mut fixed: Vec<Pass> = Vec::new();
    fixed.try_reserve_exact(total).ok()?;
    let mut left = total;
    let mut steps = CYCLE.iter().cycle();
    while left > 0 {
        match steps.next()? {
            Step::Randoms(n) => left = left.saturating_sub(*n as usize),
            Step::Patterns(all) if all.len() <= left => {
                fixed.extend(*all);
                left -= all.len();
            }
            // Too few of a group are not worth it, and are random passes.
            Step::Patterns(all) => {
                if left >= 2 && 3 * left >= all.len() {
                    let mut some = all.to_vec();
                    stream.choose(&mut some, left);
                    fixed.extend(&some[..left]);
                }
                left = 0;
            }
        }
    }
    let len = fixed.len();
    stream.choose(&mut fixed, len);
    // The random ones are spread evenly, from the first pass to the last.
    let randoms = total - len;
    let gaps = randoms.saturating_sub(1).max(1);
    let mut placed = 0;
    let mut fixed = fixed.into_iter();
    for at in 0..total {
        if at == ((total - 1) * placed).div_ceil(gaps) {
            passes.push(Random);
            placed += 1;
        } else {
            passes.push(fixed.next()?);
        }
    }
    Some(passes)
}

impl Pass {
    /// The first three bytes, as -v shows them.
    pub fn name(self) -> String {
        match self {
            Random => "random".into(),
            Fixed([a, b, c]) => format!("{a:02x}{b:02x}{c:02x}"),
            Turned([a, b, c]) => format!("{:02x}{b:02x}{c:02x}", a ^ 0x80),
        }
    }
    /// Fill a buffer that starts at a multiple of 1536 bytes in the file, where the
    /// pattern and the 512 bytes both start anew. A random pass leaves it.
    pub fn fill(self, buf: &mut [u8]) {
        let (Fixed(bytes) | Turned(bytes)) = self else {
            return;
        };
        for group in buf.chunks_mut(3) {
            group.copy_from_slice(&bytes[..group.len()]);
        }
        if matches!(self, Turned(_)) {
            buf.iter_mut().step_by(512).for_each(|byte| *byte ^= 0x80);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passes(count: u64) -> Vec<Pass> {
        plan(count, &mut Stream::new().unwrap()).unwrap()
    }

    /// Counted from the first pass, as GNU coreutils 9.7 numbers them.
    #[test]
    fn random_passes_stand_where_the_original_has_them() {
        for (count, places) in [
            (1, &[1][..]),
            (3, &[1, 2, 3]),
            (4, &[1, 4]),
            (5, &[1, 3, 5]),
            (8, &[1, 4, 6, 8]),
            (9, &[1, 5, 9]),
            (16, &[1, 4, 7, 10, 13, 16]),
            (17, &[1, 9, 17]),
            (28, &[1, 7, 12, 18, 23, 28]),
            (29, &[1, 11, 20, 29]),
            (38, &[1, 7, 12, 17, 23, 28, 33, 38]),
            (39, &[1, 14, 27, 39]),
            (52, &[1, 9, 16, 23, 31, 38, 45, 52]),
            (53, &[1, 10, 19, 27, 36, 45, 53]),
            (77, &[1, 9, 17, 24, 32, 39, 47, 55, 62, 70, 77]),
            (120, &[1, 11, 21, 31, 41, 51, 61, 71, 81, 91, 101, 111, 120]),
        ] {
            let found: Vec<_> = (1..).zip(passes(count)).collect();
            assert_eq!(found.len() as u64, count);
            let random = found.iter().filter(|(_, pass)| *pass == Random);
            let random: Vec<u64> = random.map(|(at, _)| *at).collect();
            assert_eq!(random, places, "{count}");
        }
        assert!(passes(0).is_empty());
    }

    #[test]
    fn whole_groups_of_patterns_come_first() {
        let names = |count| {
            let passes = passes(count).into_iter().filter(|&pass| pass != Random);
            let mut names: Vec<_> = passes.map(Pass::name).collect();
            names.sort();
            names
        };
        assert_eq!(names(4), ["000000", "ffffff"]);
        assert_eq!(names(8), ["000000", "555555", "aaaaaa", "ffffff"]);
        assert_eq!(
            names(16),
            [
                "000000", "249249", "492492", "555555", "6db6db", "924924", "aaaaaa", "b6db6d",
                "db6db6", "ffffff"
            ]
        );
        let mut all = names(48);
        assert_eq!(all.len(), 44);
        all.dedup();
        assert_eq!(all.len(), 44);
    }

    #[test]
    fn a_turned_pattern_marks_each_sector() {
        let mut bytes = [0; 1536];
        Turned(TRIPLES[0]).fill(&mut bytes);
        // Read from a file in the middle of the original's work.
        assert_eq!(bytes[..4], [0xa4, 0x92, 0x49, 0x24]);
        assert_eq!(bytes[510..516], [0x24, 0x92, 0xc9, 0x24, 0x92, 0x49]);
        assert_eq!(bytes[1023..1026], [0x24, 0x12, 0x49]);
        assert_eq!(Turned(TRIPLES[0]).name(), "a49249");
    }
}
