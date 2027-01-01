//! The lossy pictures of WebP: a key frame of VP8, by RFC 6386.
use super::tables::{AC, DC, MODES, TOKENS, UPDATES};
use crate::{Pixel, Result, Rows, ENDS};

/// Section 13.3: which probabilities a place of the zigzag order has.
pub const BANDS: [u8; 17] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 0];
pub const ZIGZAG: [u8; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
/// The bits behind the tokens of large numbers: section 13.2.
pub const EXTRA: [(u16, &[u8]); 6] = [
    (5, &[159]),
    (7, &[165, 145]),
    (11, &[173, 148, 140]),
    (19, &[176, 155, 140, 135]),
    (35, &[180, 157, 141, 134, 130]),
    (67, &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129]),
];
pub type Tokens = [[[[u8; 11]; 3]; 8]; 4];

/// How a square of 16 or 8 pixels is guessed: section 11.2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Mean,
    Above,
    Left,
    Slope,
    /// Each square of four pixels has a mode of its own.
    Small,
}
/// The modes of the small ones by their numbers.
pub const MEAN: u8 = 0;
pub const SLOPE: u8 = 1;
pub const ABOVE: u8 = 2;
pub const LEFT: u8 = 3;
impl Mode {
    /// What a small neighbor makes of it: section 11.3.
    pub fn small(self) -> u8 {
        match self {
            Self::Above => ABOVE,
            Self::Left => LEFT,
            Self::Slope => SLOPE,
            _ => MEAN,
        }
    }
}

pub fn size(body: &[u8]) -> Option<(usize, usize)> {
    let head = body.first_chunk::<10>()?;
    // A key frame, and its start code: section 9.1.
    if head[0] & 1 != 0 || head[3..6] != [0x9d, 1, 0x2a] {
        return None;
    }
    let two = |at: usize| (usize::from(head[at + 1]) << 8 | usize::from(head[at])) & 0x3fff;
    Some((two(6), two(8)))
}

/// The decoder of section 7. It is fast where the processor can keep it in registers, and for that
/// the loops have copies of their own.
#[derive(Clone, Copy)]
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    /// The next bits stand at the top.
    value: u64,
    count: u32,
    range: u32,
}
impl<'a> Bits<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        let mut own = Self {
            bytes,
            at: 0,
            value: 0,
            count: 0,
            range: 255,
        };
        own.fill();
        own
    }
    #[inline(always)]
    fn fill(&mut self) {
        if let Some(next) = self
            .bytes
            .get(self.at..)
            .and_then(|rest| rest.first_chunk::<8>())
        {
            self.value |= u64::from_be_bytes(*next) >> self.count;
            self.at += ((63 - self.count) >> 3) as usize;
            self.count |= 56;
            return;
        }
        while self.count <= 56 {
            // Behind the end there are zeros: section 7.3.
            if let Some(byte) = self.bytes.get(self.at) {
                self.value |= u64::from(*byte) << (56 - self.count);
                self.at += 1;
            }
            self.count += 8;
        }
    }
    #[inline(always)]
    fn bit(&mut self, likely: u8) -> bool {
        if self.count < 16 {
            self.fill();
        }
        let split = 1 + (((self.range - 1) * u32::from(likely)) >> 8);
        let top = u64::from(split) << 56;
        let is_set = self.value >= top;
        if is_set {
            self.range -= split;
            self.value -= top;
        } else {
            self.range = split;
        }
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.value <<= shift;
        self.count -= shift;
        is_set
    }
    fn flag(&mut self) -> bool {
        self.bit(128)
    }
    fn number(&mut self, count: u32) -> i32 {
        (0..count).fold(0, |sum, _| sum << 1 | i32::from(self.flag()))
    }
    /// A number, and behind it whether it is below 0.
    fn signed(&mut self, count: u32) -> i32 {
        let value = self.number(count);
        if self.flag() {
            -value
        } else {
            value
        }
    }
    fn maybe(&mut self, count: u32) -> Option<i32> {
        self.flag().then(|| self.signed(count))
    }
}

/// The steps for one segment: section 14.1. Each pair is for the first coefficient and the others.
#[derive(Clone, Copy, Default)]
pub struct Steps {
    pub luma: (i16, i16),
    /// The means of the small squares.
    pub means: (i16, i16),
    pub chroma: (i16, i16),
}
impl Steps {
    /// The changes are those of luma's first, both of the means, and both of the chroma.
    pub fn new(base: i32, changes: [i32; 5]) -> Self {
        let at = |change: i32| (base + change).clamp(0, 127) as usize;
        Self {
            luma: (DC[at(changes[0])] as i16, AC[at(0)] as i16),
            means: (
                (DC[at(changes[1])] * 2) as i16,
                (u32::from(AC[at(changes[2])]) * 155 / 100).max(8) as i16,
            ),
            chroma: (
                DC[at(changes[3])].min(132) as i16,
                AC[at(changes[4])] as i16,
            ),
        }
    }
}

struct Head {
    is_simple: bool,
    sharpness: i32,
    steps: [Steps; 4],
    /// The strength of the loop filter, for squares with one mode and with many.
    levels: [[i32; 2]; 4],
    has_map: bool,
    map: [u8; 3],
    tokens: Tokens,
    skip: Option<u8>,
}
impl Head {
    /// Read the head and the places of the partitions: sections 9.3 to 9.11 and 19.2.
    fn read(bits: &mut Bits) -> (Self, u32) {
        // The color space and the clamping do not matter: values that are out of the range are
        // clamped anyway.
        bits.number(2);
        let mut has_map = false;
        let (mut quantizers, mut filters) = ([0; 4], [0; 4]);
        let mut is_absolute = false;
        let mut map = [255; 3];
        let is_segmented = bits.flag();
        if is_segmented {
            has_map = bits.flag();
            if bits.flag() {
                is_absolute = bits.flag();
                quantizers = quantizers.map(|_| bits.maybe(7).unwrap_or(0));
                filters = filters.map(|_| bits.maybe(6).unwrap_or(0));
            }
            if has_map {
                map = map.map(|_| {
                    if bits.flag() {
                        bits.number(8) as u8
                    } else {
                        255
                    }
                });
            }
        }
        let is_simple = bits.flag();
        let level = bits.number(6);
        let sharpness = bits.number(3);
        let (mut by_frame, mut by_mode) = (0, 0);
        if bits.flag() && bits.flag() {
            for at in 0..8 {
                match (at, bits.maybe(6)) {
                    // The first ones are for key frames and for squares with many modes.
                    (0, Some(change)) => by_frame = change,
                    (4, Some(change)) => by_mode = change,
                    _ => (),
                }
            }
        }
        let partitions = 1 << bits.number(2);
        let base = bits.number(7);
        let changes = [0; 5].map(|_| bits.maybe(4).unwrap_or(0));
        let own = |values: &[i32; 4], at: usize, base: i32| match (is_segmented, is_absolute) {
            (false, _) => base,
            (_, true) => values[at],
            _ => base + values[at],
        };
        let steps =
            std::array::from_fn(|at| Steps::new(own(&quantizers, at, base).clamp(0, 127), changes));
        let levels = std::array::from_fn(|at| {
            let level = own(&filters, at, level).clamp(0, 63);
            match level {
                0 => [0, 0],
                _ => [by_frame, by_frame + by_mode].map(|change| (level + change).clamp(0, 63)),
            }
        });
        // Whether the next frame has the same probabilities.
        bits.flag();
        let mut tokens = TOKENS;
        let own = tokens.iter_mut().flatten().flatten().flatten();
        for (own, update) in own.zip(UPDATES.iter().flatten().flatten().flatten()) {
            if bits.bit(*update) {
                *own = bits.number(8) as u8;
            }
        }
        let skip = bits.flag().then(|| bits.number(8) as u8);
        let head = Self {
            is_simple,
            sharpness,
            steps,
            levels,
            has_map,
            map,
            tokens,
            skip,
        };
        (head, partitions)
    }
}

/// One of the planes, with a row above it, a column to its left, and four to its right that are
/// what the guesses take where there is no picture.
pub struct Plane {
    pub stride: usize,
    pub samples: Vec<u8>,
}
impl Plane {
    /// SIDE is how many pixels a square has, and there are so many of them.
    pub fn new(side: usize, across: usize, down: usize) -> Self {
        let stride = side * across + 1 + 4;
        let mut samples = vec![0; stride * (side * down + 1)];
        samples[..stride].fill(127);
        for row in samples.chunks_exact_mut(stride).skip(1) {
            row[0] = 129;
        }
        Self { stride, samples }
    }
    /// Where the pixel of this column and row stands.
    #[inline(always)]
    pub fn at(&self, x: usize, y: usize) -> usize {
        (y + 1) * self.stride + x + 1
    }
    /// Repeat the last pixel of a row, for the row below it.
    pub fn extend(&mut self, y: usize) {
        let end = self.at(self.stride - 5, y);
        let last = self.samples[end - 1];
        self.samples[end..end + 4].fill(last);
    }
}

/// Guess a square of SIDE pixels: sections 12.2 and 12.3. IS_FIRST says whether it stands at the
/// left and at the top.
pub fn guess(plane: &mut Plane, start: usize, side: usize, mode: Mode, is_first: (bool, bool)) {
    let stride = plane.stride;
    let above: [u8; 16] = std::array::from_fn(|x| plane.samples[start - stride + x.min(side - 1)]);
    let corner = i16::from(plane.samples[start - stride - 1]);
    let left = |y: usize| start + y * stride - 1;
    match mode {
        Mode::Above => {
            for row in plane.samples[start..].chunks_mut(stride).take(side) {
                row[..side].copy_from_slice(&above[..side]);
            }
        }
        Mode::Left => {
            for y in 0..side {
                let value = plane.samples[left(y)];
                plane.samples[left(y) + 1..][..side].fill(value);
            }
        }
        Mode::Slope => {
            for y in 0..side {
                let change = i16::from(plane.samples[left(y)]).wrapping_sub(corner);
                let row = &mut plane.samples[left(y) + 1..][..side];
                for (to, above) in row.iter_mut().zip(&above) {
                    *to = i16::from(*above).wrapping_add(change).clamp(0, 255) as u8;
                }
            }
        }
        _ => {
            let upper = above[..side]
                .iter()
                .map(|value| u32::from(*value))
                .sum::<u32>();
            let lefts = (0..side)
                .map(|y| u32::from(plane.samples[left(y)]))
                .sum::<u32>();
            let half = side as u32 / 2;
            let mean = match is_first {
                (true, true) => 128,
                (true, false) => (upper + half) / side as u32,
                (false, true) => (lefts + half) / side as u32,
                _ => (upper + lefts + side as u32) / (2 * side as u32),
            };
            for row in plane.samples[start..].chunks_mut(stride).take(side) {
                row[..side].fill(mean as u8);
            }
        }
    }
}

/// The pixels around a small square: the four to its left from the lowest one up, the corner, and
/// the eight above it.
pub type Around = [u8; 13];
/// Guess a small square: section 12.3.
#[inline(always)]
pub fn guess_small(around: &Around, mode: u8) -> [[u8; 4]; 4] {
    let edge = |at: usize| u16::from(around[at]);
    let two = |at: usize| ((edge(at) + edge(at + 1) + 1) >> 1) as u8;
    let three = |at: usize| ((edge(at - 1) + 2 * edge(at) + edge(at + 1) + 2) >> 2) as u8;
    // The first pixel above, and what the text calls E.
    const A: usize = 5;
    match mode {
        MEAN => {
            let sum = (0..4).map(|at| edge(at) + edge(A + at)).sum::<u16>();
            [[((sum + 4) >> 3) as u8; 4]; 4]
        }
        SLOPE => std::array::from_fn(|y| {
            let change = edge(3 - y) as i16 - edge(4) as i16;
            std::array::from_fn(|x| (edge(A + x) as i16 + change).clamp(0, 255) as u8)
        }),
        ABOVE => [std::array::from_fn(|x| three(A + x)); 4],
        LEFT => {
            let last = ((edge(1) + 3 * edge(0) + 2) >> 2) as u8;
            [[three(3); 4], [three(2); 4], [three(1); 4], [last; 4]]
        }
        // Down and to the left.
        4 => {
            let last = ((edge(A + 6) + 3 * edge(A + 7) + 2) >> 2) as u8;
            std::array::from_fn(|y| {
                std::array::from_fn(|x| {
                    if x + y == 6 {
                        last
                    } else {
                        three(A + 1 + x + y)
                    }
                })
            })
        }
        // Down and to the right.
        5 => std::array::from_fn(|y| std::array::from_fn(|x| three(4 + x - y))),
        // Down, and a little to the right.
        6 => [
            [two(4), two(5), two(6), two(7)],
            [three(4), three(5), three(6), three(7)],
            [three(3), two(4), two(5), two(6)],
            [three(2), three(4), three(5), three(6)],
        ],
        // Down, and a little to the left.
        7 => [
            [two(A), two(A + 1), two(A + 2), two(A + 3)],
            [three(A + 1), three(A + 2), three(A + 3), three(A + 4)],
            [two(A + 1), two(A + 2), two(A + 3), three(A + 5)],
            [three(A + 2), three(A + 3), three(A + 4), three(A + 6)],
        ],
        // To the right, and a little down.
        8 => [
            [two(3), three(4), three(5), three(6)],
            [two(2), three(3), two(3), three(4)],
            [two(1), three(2), two(2), three(3)],
            [two(0), three(1), two(1), three(2)],
        ],
        // To the right, and a little up.
        _ => {
            let last = around[0];
            let near = ((edge(1) + 3 * edge(0) + 2) >> 2) as u8;
            [
                [two(2), three(2), two(1), three(1)],
                [two(1), three(1), two(0), near],
                [two(0), near, last, last],
                [last; 4],
            ]
        }
    }
}

/// Bring back the means of the sixteen small squares: section 14.3.
pub fn unmix(own: &[i16; 16]) -> [i16; 16] {
    let own = own.map(i32::from);
    let mut half = [0i32; 16];
    for x in 0..4 {
        let (a, b) = (own[x] + own[12 + x], own[4 + x] + own[8 + x]);
        let (c, d) = (own[4 + x] - own[8 + x], own[x] - own[12 + x]);
        [half[x], half[4 + x], half[8 + x], half[12 + x]] = [a + b, c + d, a - b, d - c];
    }
    let mut out = [0; 16];
    for (out, own) in out.chunks_exact_mut(4).zip(half.chunks_exact(4)) {
        let (a, b, c, d) = (
            own[0] + own[3],
            own[1] + own[2],
            own[1] - own[2],
            own[0] - own[3],
        );
        for (out, value) in out.iter_mut().zip([a + b, c + d, a - b, d - c]) {
            *out = ((value + 3) >> 3) as i16;
        }
    }
    out
}

/// Add what the coefficients say to a small square: sections 14.4 and 14.5.
#[inline(always)]
pub fn add(own: &[i16; 16], samples: &mut [u8], start: usize, stride: usize) {
    let sum = |row: &mut [u8], change: [i32; 4]| {
        for (to, change) in row.iter_mut().zip(change) {
            *to = i32::from(*to).wrapping_add(change).clamp(0, 255) as u8;
        }
    };
    if own[1..] == [0; 15] {
        if own[0] == 0 {
            return;
        }
        let change = (i32::from(own[0]) + 4) >> 3;
        for y in 0..4 {
            sum(&mut samples[start + y * stride..][..4], [change; 4]);
        }
        return;
    }
    let turn = |a: [i32; 4], b: [i32; 4], c: [i32; 4], d: [i32; 4]| -> [[i32; 4]; 4] {
        let mut out = [[0; 4]; 4];
        for x in 0..4 {
            let large = |value: i32| value.wrapping_add(value.wrapping_mul(20091) >> 16);
            let small = |value: i32| value.wrapping_mul(35468) >> 16;
            let (sum, less) = (a[x].wrapping_add(c[x]), a[x].wrapping_sub(c[x]));
            let inner = small(b[x]).wrapping_sub(large(d[x]));
            let outer = large(b[x]).wrapping_add(small(d[x]));
            out[0][x] = sum.wrapping_add(outer);
            out[1][x] = less.wrapping_add(inner);
            out[2][x] = less.wrapping_sub(inner);
            out[3][x] = sum.wrapping_sub(outer);
        }
        out
    };
    let row = |y: usize| -> [i32; 4] { std::array::from_fn(|x| own[y * 4 + x].into()) };
    let half = turn(row(0), row(1), row(2), row(3));
    let column = |x: usize| [half[0][x], half[1][x], half[2][x], half[3][x]];
    let whole = turn(column(0), column(1), column(2), column(3));
    for y in 0..4 {
        let change = std::array::from_fn(|x| whole[x][y].wrapping_add(4) >> 3);
        sum(&mut samples[start + y * stride..][..4], change);
    }
}

/// Read the tokens of one small square, and tell at which place it ended.
#[inline(always)]
fn tokens(
    bits: &mut Bits,
    likely: &[[[u8; 11]; 3]; 8],
    context: usize,
    first: usize,
    (dc, ac): (i16, i16),
    out: &mut [i16; 16],
) -> usize {
    let mut at = first;
    let mut own = &likely[usize::from(BANDS[at])][context];
    if !bits.bit(own[0]) {
        return at;
    }
    loop {
        while !bits.bit(own[1]) {
            at += 1;
            if at == 16 {
                return 16;
            }
            own = &likely[usize::from(BANDS[at])][0];
        }
        let next = &likely[usize::from(BANDS[at + 1])];
        let value;
        if !bits.bit(own[2]) {
            value = 1;
            own = &next[1];
        } else {
            value = if !bits.bit(own[3]) {
                match (bits.bit(own[4]), own[5]) {
                    (false, _) => 2,
                    (_, likely) => 3 + u16::from(bits.bit(likely)),
                }
            } else {
                let class = if !bits.bit(own[6]) {
                    usize::from(bits.bit(own[7]))
                } else {
                    let high = usize::from(bits.bit(own[8]));
                    2 + 2 * high + usize::from(bits.bit(own[9 + high]))
                };
                let (base, extra) = EXTRA[class];
                base + extra
                    .iter()
                    .fold(0, |sum, likely| sum << 1 | u16::from(bits.bit(*likely)))
            };
            own = &next[2];
        }
        let value = if bits.flag() {
            -(value as i16)
        } else {
            value as i16
        };
        out[usize::from(ZIGZAG[at])] = value.wrapping_mul(if at == 0 { dc } else { ac });
        at += 1;
        if at == 16 || !bits.bit(own[0]) {
            return at;
        }
    }
}

/// What the loop filter needs to know of a square.
#[derive(Clone, Copy, Default)]
struct Edge {
    level: u8,
    has_inner: bool,
}

/// Read a frame. ALPHA is how much each pixel hides, if the picture has transparency.
pub fn read(body: &[u8], alpha: Option<&[u8]>, step: usize, rows: &mut dyn Rows) -> Result<()> {
    let (width, height) = size(body).ok_or(ENDS)?;
    let tag = usize::from(body[0]) | usize::from(body[1]) << 8 | usize::from(body[2]) << 16;
    let (first, rest) = body[10..].split_at_checked(tag >> 5).ok_or(ENDS)?;
    let mut bits = Bits::new(first);
    let (head, count) = Head::read(&mut bits);
    let mut bits = bits;
    // The sizes of all partitions but the last one stand ahead of them: section 9.5.
    let count = count as usize;
    let (sizes, mut rest) = rest.split_at_checked(3 * (count - 1)).ok_or(ENDS)?;
    let mut parts = Vec::with_capacity(count);
    for own in sizes.chunks_exact(3) {
        let length = usize::from(own[0]) | usize::from(own[1]) << 8 | usize::from(own[2]) << 16;
        let (own, after) = rest.split_at(length.min(rest.len()));
        parts.push(Bits::new(own));
        rest = after;
    }
    parts.push(Bits::new(rest));

    let (across, down) = (width.div_ceil(16), height.div_ceil(16));
    let mut luma = Plane::new(16, across, down);
    let mut chroma = [Plane::new(8, across, down), Plane::new(8, across, down)];
    let mut edges = vec![Edge::default(); across * down];
    // The modes of the small squares above, and whether they and those of the chroma and the means
    // have any coefficients.
    let mut modes = vec![[MEAN; 4]; across];
    let mut above = vec![[0u8; 9]; across];
    for y in 0..down {
        let mut part = parts[y % count];
        let mut left_modes = [MEAN; 4];
        let mut left = [0u8; 9];
        for x in 0..across {
            // The head of the square: section 19.3.
            let segment = match head.has_map {
                true if bits.bit(head.map[0]) => 2 + usize::from(bits.bit(head.map[2])),
                true => usize::from(bits.bit(head.map[1])),
                false => 0,
            };
            let is_empty = head.skip.is_some_and(|likely| bits.bit(likely));
            let mode = match bits.bit(145) {
                false => Mode::Small,
                true => {
                    let is_late = bits.bit(156);
                    match (is_late, bits.bit(if is_late { 128 } else { 163 })) {
                        (false, false) => Mode::Mean,
                        (false, true) => Mode::Above,
                        (true, false) => Mode::Left,
                        (true, true) => Mode::Slope,
                    }
                }
            };
            let mut small = [mode.small(); 16];
            if mode == Mode::Small {
                for at in 0..16 {
                    let upper = if at < 4 { modes[x][at] } else { small[at - 4] };
                    let before = if at % 4 == 0 {
                        left_modes[at / 4]
                    } else {
                        small[at - 1]
                    };
                    let likely = &MODES[usize::from(upper)][usize::from(before)];
                    small[at] = small_mode(&mut bits, likely);
                }
            }
            modes[x] = [small[12], small[13], small[14], small[15]];
            left_modes = [small[3], small[7], small[11], small[15]];
            let chroma_mode = match bits.bit(142) {
                false => Mode::Mean,
                true if !bits.bit(114) => Mode::Above,
                true if bits.bit(183) => Mode::Slope,
                true => Mode::Left,
            };

            let steps = &head.steps[segment];
            let mut waves = [[0i16; 16]; 24];
            let mut has_waves = false;
            let above = &mut above[x];
            if is_empty {
                // What the means of the last square with means had stays.
                above[..8].fill(0);
                left[..8].fill(0);
                if mode != Mode::Small {
                    (above[8], left[8]) = (0, 0);
                }
            } else {
                let (kind, first) = if mode == Mode::Small { (3, 0) } else { (0, 1) };
                if first == 1 {
                    let mut means = [0; 16];
                    let context = usize::from(above[8] + left[8]);
                    let end = tokens(
                        &mut part,
                        &head.tokens[1],
                        context,
                        0,
                        steps.means,
                        &mut means,
                    );
                    (above[8], left[8]) = (u8::from(end > 0), u8::from(end > 0));
                    has_waves |= end > 0;
                    if end > 0 {
                        for (own, mean) in waves.iter_mut().zip(unmix(&means)) {
                            own[0] = mean;
                        }
                    }
                }
                for (at, own) in waves.iter_mut().enumerate() {
                    // Four columns of luma, and then two of each of the others.
                    let (up, side, kind, first, steps) = match at {
                        0..16 => (at % 4, at / 4, kind, first, steps.luma),
                        _ => {
                            let plane = 4 + (at - 16) / 4 * 2;
                            (plane + at % 2, plane + at % 4 / 2, 2, 0, steps.chroma)
                        }
                    };
                    let context = usize::from(above[up] + left[side]);
                    let end = tokens(&mut part, &head.tokens[kind], context, first, steps, own);
                    let has_any = end > first;
                    (above[up], left[side]) = (u8::from(has_any), u8::from(has_any));
                    has_waves |= has_any;
                }
            }
            edges[y * across + x] = Edge {
                level: head.levels[segment][usize::from(mode == Mode::Small)] as u8,
                has_inner: has_waves || mode == Mode::Small,
            };

            let start = luma.at(x * 16, y * 16);
            let is_first = (x == 0, y == 0);
            if mode == Mode::Small {
                let stride = luma.stride;
                let right = start - stride + 16;
                let right: [u8; 4] = std::array::from_fn(|at| luma.samples[right + at]);
                for (at, (own, mode)) in waves.iter().zip(small).enumerate() {
                    let start = start + at / 4 * 4 * stride + at % 4 * 4;
                    let around = around(&luma, start, (at % 4 == 3).then_some(right));
                    let guess = guess_small(&around, mode);
                    for (row, guess) in luma.samples[start..].chunks_mut(stride).zip(guess) {
                        row[..4].copy_from_slice(&guess);
                    }
                    add(own, &mut luma.samples, start, stride);
                }
            } else {
                guess(&mut luma, start, 16, mode, is_first);
                if has_waves {
                    for (at, own) in waves[..16].iter().enumerate() {
                        let start = start + at / 4 * 4 * luma.stride + at % 4 * 4;
                        add(own, &mut luma.samples, start, luma.stride);
                    }
                }
            }
            for (plane, waves) in chroma.iter_mut().zip(waves[16..].chunks_exact(4)) {
                let start = plane.at(x * 8, y * 8);
                guess(plane, start, 8, chroma_mode, is_first);
                if has_waves {
                    for (at, own) in waves.iter().enumerate() {
                        let start = start + at / 2 * 4 * plane.stride + at % 2 * 4;
                        add(own, &mut plane.samples, start, plane.stride);
                    }
                }
            }
        }
        luma.extend(y * 16 + 15);
        parts[y % count] = part;
    }
    super::smooth::smooth(
        &mut luma,
        &mut chroma,
        across,
        head.is_simple,
        head.sharpness,
        |at| (edges[at].level.into(), edges[at].has_inner),
    );
    paint(&luma, &chroma, (width, height), alpha, step, rows);
    Ok(())
}

#[inline(always)]
fn small_mode(bits: &mut Bits, likely: &[u8; 9]) -> u8 {
    // The tree of section 11.2.
    if !bits.bit(likely[0]) {
        return MEAN;
    }
    if !bits.bit(likely[1]) {
        return SLOPE;
    }
    if !bits.bit(likely[2]) {
        return ABOVE;
    }
    if !bits.bit(likely[3]) {
        if !bits.bit(likely[4]) {
            return LEFT;
        }
        return 5 + u8::from(bits.bit(likely[5]));
    }
    if !bits.bit(likely[6]) {
        return 4;
    }
    if !bits.bit(likely[7]) {
        return 7;
    }
    8 + u8::from(bits.bit(likely[8]))
}

/// The pixels around a small square. Those at the right of a large one take what is above that one
/// for their upper right, for what is there has no pixels yet.
#[inline(always)]
pub fn around(plane: &Plane, start: usize, right: Option<[u8; 4]>) -> Around {
    let stride = plane.stride;
    let mut out = [0; 13];
    for (at, to) in out[..5].iter_mut().enumerate() {
        *to = plane.samples[start + 3 * stride - at * stride - 1];
    }
    out[5..].copy_from_slice(&plane.samples[start - stride..][..8]);
    if let Some(right) = right {
        out[9..].copy_from_slice(&right);
    }
    out
}

/// Give the rows of the picture. Where the pixels come as the mean of four, the chroma has just as
/// many, and otherwise those in between are means of their neighbors.
fn paint(
    luma: &Plane,
    chroma: &[Plane; 2],
    (width, height): (usize, usize),
    alpha: Option<&[u8]>,
    step: usize,
    rows: &mut dyn Rows,
) {
    let half = (width.div_ceil(2), height.div_ceil(2));
    let wide = width.div_ceil(step);
    let mut line = vec![[0, 0, 0, 255]; wide];
    if step == 2 {
        // The last pixel of an odd width stands for its neighbor, too, and so does a row.
        for y in 0..half.1 {
            let lower = (2 * y + 1).min(height - 1);
            let row = |y: usize| &luma.samples[luma.at(0, y)..][..width];
            let (upper, lower) = (row(2 * y), row(lower));
            let [blue, red] = chroma
                .each_ref()
                .map(|own| &own.samples[own.at(0, y)..][..half.0]);
            let pairs = upper.chunks(2).zip(lower.chunks(2));
            for ((to, (upper, lower)), (blue, red)) in
                line.iter_mut().zip(pairs).zip(blue.iter().zip(red))
            {
                let sum = |own: &[u8]| u32::from(own[0]) + u32::from(own[own.len() - 1]);
                *to = color(
                    (sum(upper) + sum(lower)) * 4,
                    u32::from(*blue) * 16,
                    u32::from(*red) * 16,
                );
            }
            rows.row(&line);
        }
        return;
    }
    // The sums have four bits behind the point.
    let mut sums = [vec![0u16; half.0 * 2], vec![0u16; half.0 * 2]];
    for y in 0..height {
        for (plane, sums) in chroma.iter().zip(&mut sums) {
            let own = y / 2;
            let near = match y % 2 {
                0 => own.saturating_sub(1),
                _ => (own + 1).min(half.1 - 1),
            };
            let row = |y: usize| &plane.samples[plane.at(0, y)..][..half.0];
            spread(row(own), row(near), sums);
        }
        let own = &luma.samples[luma.at(0, y)..][..width];
        let [blue, red] = &sums;
        for ((to, own), (blue, red)) in line.iter_mut().zip(own).zip(blue.iter().zip(red)) {
            *to = color(u32::from(*own) * 16, u32::from(*blue), u32::from(*red));
        }
        if let Some(alpha) = alpha {
            for (to, alpha) in line.iter_mut().zip(&alpha[y * width..]) {
                to[3] = *alpha;
            }
        }
        rows.row(&line);
    }
}
fn spread(own: &[u8], near: &[u8], out: &mut [u16]) {
    let sum = |at: usize| 3 * u16::from(own[at]) + u16::from(near[at]);
    let last = own.len() - 1;
    let mut before = sum(0);
    for (at, pair) in out.chunks_exact_mut(2).enumerate() {
        let this = sum(at);
        let after = sum((at + 1).min(last));
        pair[0] = 3 * this + before;
        pair[1] = 3 * this + after;
        before = this;
    }
}
/// A color of BT.601, of which the luma goes from 16 to 235 and the chroma from 16 to 240. All
/// come with four bits behind the point.
#[inline(always)]
fn color(luma: u32, blue: u32, red: u32) -> Pixel {
    let luma = (luma as i32).wrapping_sub(16 << 4).wrapping_mul(19077);
    let blue = (blue as i32).wrapping_sub(128 << 4);
    let red = (red as i32).wrapping_sub(128 << 4);
    let clamp = |sum: i32| (sum.wrapping_add(1 << 17) >> 18).clamp(0, 255) as u8;
    [
        clamp(luma.wrapping_add(red.wrapping_mul(26149))),
        clamp(
            luma.wrapping_sub(blue.wrapping_mul(6419))
                .wrapping_sub(red.wrapping_mul(13320)),
        ),
        clamp(luma.wrapping_add(blue.wrapping_mul(33050))),
        255,
    ]
}
