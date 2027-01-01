//! Packing the transparency of a picture as a lossless one, whose green is that: RFC 9649
//! section 3.
use crate::codes::{lengths, places};

/// The bits of the picture, the lowest of each byte first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    hold: u64,
    held: u32,
}
impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.hold |= u64::from(value) << self.held;
        self.held += count;
        while self.held >= 8 {
            self.bytes.push(self.hold as u8);
            self.hold >>= 8;
            self.held -= 8;
        }
    }
    /// Write a code by its lengths, and give the bits of each symbol: section 3.7.2.1.
    fn code(&mut self, counts: &[u32]) -> Vec<(u32, u32)> {
        let used: Vec<usize> = (0..counts.len()).filter(|at| counts[*at] > 0).collect();
        let mut codes = vec![(0, 0); counts.len()];
        if used.len() <= 1 && used.first().is_none_or(|symbol| *symbol < 256) {
            // One symbol takes no bits.
            self.put(0b101, 3);
            self.put(used.first().copied().unwrap_or(0) as u32, 8);
            return codes;
        }
        let own = lengths(counts, 15);
        // The lengths are symbols of a code themselves, with a sign for each run of equal ones.
        let mut signs: Vec<(u8, u32, u32)> = Vec::new();
        let mut at = 0;
        let end = own
            .iter()
            .rposition(|length| *length > 0)
            .map_or(0, |last| last + 1);
        while at < end {
            let length = own[at];
            let mut run = own[at..end]
                .iter()
                .take_while(|other| **other == length)
                .count();
            at += run;
            if length > 0 {
                signs.push((length, 0, 0));
                run -= 1;
            }
            while run > 0 {
                let part = match (length, run) {
                    (0, 11..) => {
                        let part = run.min(138);
                        signs.push((18, part as u32 - 11, 7));
                        part
                    }
                    (0, 3..) => {
                        signs.push((17, run as u32 - 3, 3));
                        run
                    }
                    (1.., 3..) => {
                        let part = run.min(6);
                        signs.push((16, part as u32 - 3, 2));
                        part
                    }
                    _ => {
                        signs.push((length, 0, 0));
                        1
                    }
                };
                run -= part;
            }
        }
        let mut sign_counts = [0u32; 19];
        signs
            .iter()
            .for_each(|(sign, ..)| sign_counts[usize::from(*sign)] += 1);
        let sign_lengths = lengths(&sign_counts, 7);
        self.put(0, 1);
        self.put(15, 4);
        for place in super::lossless::ORDER {
            self.put(sign_lengths[place].into(), 3);
        }
        // How many signs there are, for those behind the last one are not written.
        let count = signs.len() as u32 - 2.min(signs.len() as u32);
        let width = (32 - count.leading_zeros()).max(2).next_multiple_of(2);
        self.put(1, 1);
        self.put((width - 2) / 2, 3);
        self.put(count, width);
        let sign_codes = bits_of(&sign_lengths);
        for (sign, extra, width) in &signs {
            let (code, length) = sign_codes[usize::from(*sign)];
            self.put(code, length);
            self.put(*extra, *width);
        }
        codes.copy_from_slice(&bits_of(&own));
        codes
    }
}
/// The bits of each symbol, with the first one at the bottom. One symbol alone takes none.
fn bits_of(lengths: &[u8]) -> Vec<(u32, u32)> {
    let mut codes = vec![(0, 0); lengths.len()];
    let places = places(lengths);
    if places.len() == 1 {
        return codes;
    }
    let (mut code, mut length) = (0u32, 0u32);
    for symbol in places {
        let own = u32::from(lengths[symbol]);
        code <<= own - length;
        length = own;
        codes[symbol] = (code.reverse_bits() >> (32 - own), own);
        code += 1;
    }
    codes
}

/// The prefix code of a length or a distance, and the bits behind it: section 3.6.2.2.
fn number(value: usize) -> (usize, u32, u32) {
    let rest = value - 1;
    if rest < 4 {
        return (rest, 0, 0);
    }
    let extra = rest.ilog2() - 1;
    let code = 2 * (extra as usize + 1) + (rest >> extra & 1);
    (code, (rest & ((1 << extra) - 1)) as u32, extra)
}

enum Item {
    Value(u8),
    /// A length, and a distance by its number.
    Copy(usize, usize),
}
/// An item in the space of a pixel. A copy has a length of 4 at least, less one at the top, and
/// a number of the distance from 1 on, less one.
struct Small(u32);
impl Small {
    fn new(length: usize, far: usize) -> Self {
        Self(((length - 1) << 20 | (far - 1)) as u32)
    }
    fn item(&self) -> Item {
        match self.0 >> 20 {
            0 => Item::Value(self.0 as u8),
            length => Item::Copy(length as usize + 1, (self.0 as usize & (FAR - 1)) + 1),
        }
    }
}
const MOST: usize = 4096;
/// The largest number that the forty codes of a distance have: section 3.6.2.2.
const FAR: usize = 1 << 20;

/// Find what came already.
fn items(values: &[u8], width: usize) -> Vec<Small> {
    let mut items = Vec::with_capacity(values.len());
    // The last place of each start of four values.
    let mut last = vec![usize::MAX; 1 << 14];
    let hash = |at: usize| {
        let own = values[at..].first_chunk::<4>()?;
        Some((u32::from_le_bytes(*own).wrapping_mul(0x9e37_79b1) >> 18) as usize)
    };
    let length = |at: usize, far: usize| match at.checked_sub(far) {
        Some(from) if far > 0 => {
            let pairs = values[at..].iter().zip(&values[from..]).take(MOST);
            pairs.take_while(|(one, other)| one == other).count()
        }
        _ => 0,
    };
    let mut at = 0;
    while at < values.len() {
        let place = hash(at).map(|own| std::mem::replace(&mut last[own], at));
        let found = place.and_then(|place| at.checked_sub(place));
        let found = found.filter(|far| far + 120 <= FAR).unwrap_or(0);
        // The row above and the value before are the best guesses, and have the shortest numbers.
        let tries = [(1, 2), (width, 1), (found, found + 120)];
        let best = tries.map(|(far, code)| (length(at, far), code));
        let best = best
            .into_iter()
            .fold((0, 0), |best, own| if own.0 > best.0 { own } else { best });
        if best.0 < 4 {
            items.push(Small(values[at].into()));
            at += 1;
            continue;
        }
        items.push(Small::new(best.0, best.1));
        for at in at + 1..(at + best.0).min(at + 32) {
            if let Some(own) = hash(at) {
                last[own] = at;
            }
        }
        at += best.0;
    }
    items
}

pub fn pack(values: &[u8], width: usize) -> Vec<u8> {
    let items = items(values, width);
    let mut greens = [0u32; 256 + 24];
    let mut distances = [0u32; 40];
    for item in &items {
        match item.item() {
            Item::Value(value) => greens[usize::from(value)] += 1,
            Item::Copy(length, far) => {
                greens[256 + number(length).0] += 1;
                distances[number(far).0] += 1;
            }
        }
    }
    let mut bits = Bits::default();
    // No changes of the colors, no cache, and one group of codes for all places.
    bits.put(0, 3);
    let greens = bits.code(&greens);
    for _ in 0..3 {
        bits.code(&[]);
    }
    let distances = bits.code(&distances);
    for item in &items {
        match item.item() {
            Item::Value(value) => {
                let (code, length) = greens[usize::from(value)];
                bits.put(code, length);
            }
            Item::Copy(length, far) => {
                let pairs = [(&greens, 256, length), (&distances, 0, far)];
                for (codes, first, value) in pairs {
                    let (symbol, extra, count) = number(value);
                    let (code, length) = codes[first + symbol];
                    bits.put(code, length);
                    bits.put(extra, count);
                }
            }
        }
    }
    bits.put(0, 7);
    bits.bytes
}

/// A picture of 256 by 256 points can have 4096 groups of codes, and each of them long ones.
#[test]
fn many_codes_have_a_limit() {
    for (count, is_right) in [(64, true), (4096, false)] {
        let mut bits = Bits::default();
        // No changes of the colors, no cache, and groups for squares of four points.
        bits.put(0b100, 3);
        bits.put(0, 3);
        // The group of each square, half in the green and half in the red of an image.
        bits.put(0, 1);
        let codes = [bits.code(&[1; 256]), bits.code(&[1; 256])];
        for _ in 0..3 {
            bits.code(&[]);
        }
        for place in 0..4096 {
            let place = place % count;
            for (codes, value) in codes.iter().zip([place & 255, place >> 8]) {
                let (code, length) = codes[value];
                bits.put(code, length);
            }
        }
        let mut counts = [1; 256];
        counts[0] = 1 << 20;
        for _ in 0..count {
            for _ in 0..4 {
                assert_eq!(bits.code(&counts)[0], (0, 1));
            }
            bits.code(&[]);
        }
        bits.bytes.resize(bits.bytes.len() + (4 << 16) / 8 + 1, 0);
        bu_sys::measure::reset();
        let own = super::lossless::read(&bits.bytes, 256, 256);
        let most = bu_sys::measure::most();
        assert!(most < 5 << 20, "{count}: {most}");
        assert_eq!(own.is_ok_and(|own| own == [[0; 4]; 1 << 16]), is_right);
    }
}
