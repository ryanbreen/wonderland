//! Writing a lossy picture: a key frame of VP8, by RFC 6386.
use super::{
    lossy::{
        add, around, guess, guess_small, unmix, Mode, Plane, Steps, Tokens, BANDS, EXTRA, MEAN,
        ZIGZAG,
    },
    tables::{AC, MODES, TOKENS, UPDATES},
};
use crate::{field, Picture, Result, ENDS};

/// The encoder of section 7.
struct Bits {
    bytes: Vec<u8>,
    low: u64,
    range: u32,
    /// How many bits of LOW stand above the eight of the range.
    count: u32,
}
impl Bits {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            low: 0,
            range: 255,
            count: 0,
        }
    }
    #[inline(always)]
    fn bit(&mut self, likely: u8, is_set: bool) {
        let split = 1 + (((self.range - 1) * u32::from(likely)) >> 8);
        if is_set {
            self.low += u64::from(split);
            self.range -= split;
        } else {
            self.range = split;
        }
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.low <<= shift;
        self.count += shift;
        if self.count >= 40 {
            self.send();
        }
    }
    fn send(&mut self) {
        while self.count >= 8 {
            if self.low >> (self.count + 8) != 0 {
                // One more goes to the bytes that are there already.
                for byte in self.bytes.iter_mut().rev() {
                    *byte = byte.wrapping_add(1);
                    if *byte != 0 {
                        break;
                    }
                }
                self.low &= (1 << (self.count + 8)) - 1;
            }
            self.bytes.push((self.low >> self.count) as u8);
            self.low &= (1 << self.count) - 1;
            self.count -= 8;
        }
    }
    fn number(&mut self, value: u32, count: u32) {
        for at in (0..count).rev() {
            self.bit(128, value >> at & 1 != 0);
        }
    }
    fn finish(mut self) -> Vec<u8> {
        self.send();
        self.low <<= 16;
        self.count += 16;
        self.send();
        self.bytes
    }
}

/// From samples to coefficients, so that section 14.4 brings them back.
#[inline(always)]
fn forward(own: &[[i32; 4]; 4]) -> [i16; 16] {
    let turn = |a: i32, b: i32, c: i32, d: i32| {
        let (outer, inner, far, near) = (a + d, b + c, a - d, b - c);
        [
            outer + inner,
            (far * 85627 + near * 35468 + 32768) >> 16,
            outer - inner,
            (far * 35468 - near * 85627 + 32768) >> 16,
        ]
    };
    let half = own.map(|row| turn(row[0], row[1], row[2], row[3]));
    let mut out = [0; 16];
    for x in 0..4 {
        let column = turn(half[0][x], half[1][x], half[2][x], half[3][x]);
        for (y, value) in column.into_iter().enumerate() {
            out[y * 4 + x] = ((value + 1) >> 1) as i16;
        }
    }
    out
}
/// The means of the sixteen small squares, so that section 14.3 brings them back.
fn mix(own: [i32; 16]) -> [i16; 16] {
    let turn = |a: i32, b: i32, c: i32, d: i32| {
        [a + b + c + d, a + b - c - d, a - b - c + d, a - b + c - d]
    };
    let mut half = [0; 16];
    for y in 0..4 {
        let row = turn(own[y * 4], own[y * 4 + 1], own[y * 4 + 2], own[y * 4 + 3]);
        half[y * 4..y * 4 + 4].copy_from_slice(&row);
    }
    let mut out = [0; 16];
    for x in 0..4 {
        let column = turn(half[x], half[4 + x], half[8 + x], half[12 + x]);
        for (y, value) in column.into_iter().enumerate() {
            out[y * 4 + x] = ((value + (value > 0) as i32) >> 1) as i16;
        }
    }
    out
}

/// Divide by the steps, so that OWN has what a reader will have, and give the numbers in the
/// order of the file, where the last one that is not 0 ends, and about how many bits they take.
#[inline(always)]
fn divide(own: &mut [i16; 16], first: usize, (dc, ac): (i16, i16)) -> ([i16; 16], usize, f32) {
    let mut out = [0; 16];
    let (mut end, mut bits) = (first, 0.5);
    for at in first..16 {
        let place = usize::from(ZIGZAG[at]);
        let step = i32::from(if at == 0 { dc } else { ac });
        let value = i32::from(own[place]);
        // A small number that becomes 0 saves more than it costs.
        let bias = if at == 0 { step / 2 } else { step * 3 / 8 };
        let size = ((value.abs() + bias) / step).min(2047);
        let level = if value < 0 { -size } else { size };
        own[place] = (level * step) as i16;
        out[at] = level as i16;
        if size > 0 {
            bits += (at - end) as f32 * 0.6 + LEVELS[size.min(63) as usize];
            end = at + 1;
        }
    }
    (out, end, bits)
}
/// About how many bits a number takes, with its sign.
static LEVELS: [f32; 64] = {
    let mut out = [0.0; 64];
    let mut at = 1;
    while at < 64 {
        // 3 and one and a half for each doubling.
        out[at] = 2.5 + 1.6 * (32 - (at as u32).leading_zeros()) as f32;
        at += 1;
    }
    out
};

/// The numbers of a small square, and the kind of its probabilities.
struct Square {
    kind: usize,
    first: usize,
    levels: [i16; 16],
    end: usize,
}
struct Large {
    mode: Mode,
    small: [u8; 16],
    chroma: Mode,
    /// The means, if one mode is for all, the sixteen of the luma, and the eight of the chroma.
    squares: Vec<Square>,
}
impl Large {
    fn is_empty(&self) -> bool {
        self.squares.iter().all(|own| own.end == own.first)
    }
}

/// The planes of the picture, with their last pixels repeated up to whole squares.
fn planes(picture: &Picture, across: usize, down: usize) -> [Plane; 3] {
    let (width, height) = (picture.width, picture.height);
    let mut luma = Plane::new(16, across, down);
    let mut chroma = [Plane::new(8, across, down), Plane::new(8, across, down)];
    let row = |y: usize| &picture.pixels[y.min(height - 1) * width..][..width];
    for y in 0..down * 16 {
        let start = luma.at(0, y);
        let out = &mut luma.samples[start..start + across * 16];
        for (to, pixel) in out.iter_mut().zip(row(y)) {
            let [r, g, b, _] = pixel.map(i32::from);
            *to = ((r * 16839 + g * 33059 + b * 6420 + (16 << 16) + 32768) >> 16) as u8;
        }
        let last = out[width - 1];
        out[width..].fill(last);
    }
    for y in 0..down * 8 {
        let rows = [row(2 * y), row(2 * y + 1)];
        for x in 0..across * 8 {
            let sides = [2 * x, 2 * x + 1].map(|x| x.min(width - 1));
            let own = rows
                .iter()
                .flat_map(|row| sides.map(|x| row[x].map(i32::from)));
            let sum = own.fold([0; 3], |sum, own| {
                [sum[0] + own[0], sum[1] + own[1], sum[2] + own[2]]
            });
            let [r, g, b] = sum;
            let shares = [(-9719, -19081, 28800), (28800, -24116, -4684)];
            for (plane, (red, green, blue)) in chroma.iter_mut().zip(shares) {
                let sum = r * red + g * green + b * blue + (128 << 18) + (1 << 17);
                let at = plane.at(x, y);
                plane.samples[at] = (sum >> 18).clamp(0, 255) as u8;
            }
        }
    }
    let [blue, red] = chroma;
    [luma, blue, red]
}

#[inline(always)]
fn error(one: &Plane, other: &Plane, start: usize, side: usize) -> f32 {
    let mut sum = 0i32;
    for y in 0..side {
        let start = start + y * one.stride;
        let rows = one.samples[start..start + side]
            .iter()
            .zip(&other.samples[start..start + side]);
        for (one, other) in rows {
            let far = i32::from(*one).wrapping_sub(i32::from(*other));
            sum = sum.wrapping_add(far.wrapping_mul(far));
        }
    }
    sum as f32
}
/// What the guess leaves of a small square.
#[inline(always)]
fn rest(source: &Plane, own: &Plane, start: usize) -> [[i32; 4]; 4] {
    std::array::from_fn(|y| {
        let start = start + y * own.stride;
        std::array::from_fn(|x| {
            i32::from(source.samples[start + x]) - i32::from(own.samples[start + x])
        })
    })
}
fn save(plane: &Plane, start: usize) -> [[u8; 16]; 16] {
    std::array::from_fn(|y| {
        let start = start + y * plane.stride;
        std::array::from_fn(|x| plane.samples[start + x])
    })
}

const ALL: [Mode; 4] = [Mode::Mean, Mode::Above, Mode::Left, Mode::Slope];

struct Writer {
    source: [Plane; 3],
    /// What a reader has so far.
    own: [Plane; 3],
    steps: Steps,
    /// How much of an error is worth a bit.
    worth: f32,
    /// Whether the small squares of a large one may have modes of their own.
    has_small: bool,
}
impl Writer {
    /// The mode that leaves the least of a square.
    fn best(
        &mut self,
        planes: std::ops::Range<usize>,
        start: usize,
        side: usize,
        is_first: (bool, bool),
    ) -> Mode {
        let mut best = (f32::MAX, Mode::Mean);
        for (cost, mode) in (0..).zip(ALL) {
            let mut sum = self.worth * [2.5, 2.7, 3.2, 3.8][cost as usize];
            for at in planes.clone() {
                guess(&mut self.own[at], start, side, mode, is_first);
                sum += error(&self.source[at], &self.own[at], start, side);
            }
            if sum < best.0 {
                best = (sum, mode);
            }
        }
        for at in planes {
            guess(&mut self.own[at], start, side, best.1, is_first);
        }
        best.1
    }

    fn large(&mut self, x: usize, y: usize, above: &[u8; 4], left: &[u8; 4]) -> Large {
        let is_first = (x == 0, y == 0);
        let start = self.own[0].at(x * 16, y * 16);
        let stride = self.own[0].stride;
        let mode = self.best(0..1, start, 16, is_first);
        // One mode for all: the means of the small squares have a transform of their own.
        let mut waves = [[0i16; 16]; 16];
        let mut means = [0; 16];
        let place = |at: usize| start + at / 4 * 4 * stride + at % 4 * 4;
        for at in 0..16 {
            waves[at] = forward(&rest(&self.source[0], &self.own[0], place(at)));
            means[at] = waves[at][0].into();
        }
        let mut means = mix(means);
        let (levels, end, mut bits) = divide(&mut means, 0, self.steps.means);
        let mut squares = Vec::with_capacity(25);
        squares.push(Square {
            kind: 1,
            first: 0,
            levels,
            end,
        });
        let means = unmix(&means);
        for (at, own) in waves.iter_mut().enumerate() {
            let (levels, end, more) = divide(own, 1, self.steps.luma);
            bits += more;
            squares.push(Square {
                kind: 0,
                first: 1,
                levels,
                end,
            });
            own[0] = means[at];
            add(own, &mut self.own[0].samples, place(at), stride);
        }
        let far = error(&self.source[0], &self.own[0], start, 16);
        let mut out = Large {
            mode,
            small: [mode.small(); 16],
            chroma: Mode::Mean,
            squares,
        };
        let cost = far + self.worth * bits;
        // Where hardly anything is left, more modes do not pay.
        if self.has_small && cost > self.worth * 20.0 {
            let saved = save(&self.own[0], start);
            if let Some((small, squares)) = self.small(start, above, left, cost) {
                (out.mode, out.small, out.squares) = (Mode::Small, small, squares);
            } else {
                for (y, row) in saved.iter().enumerate() {
                    self.own[0].samples[start + y * stride..][..16].copy_from_slice(row);
                }
            }
        }
        let start = self.own[1].at(x * 8, y * 8);
        out.chroma = self.best(1..3, start, 8, is_first);
        let stride = self.own[1].stride;
        for plane in 1..3 {
            for at in 0..4 {
                let start = start + at / 2 * 4 * stride + at % 2 * 4;
                let mut own = forward(&rest(&self.source[plane], &self.own[plane], start));
                let (levels, end, _) = divide(&mut own, 0, self.steps.chroma);
                out.squares.push(Square {
                    kind: 2,
                    first: 0,
                    levels,
                    end,
                });
                add(&own, &mut self.own[plane].samples, start, stride);
            }
        }
        out
    }

    /// A mode for each small square, unless that costs more than MOST.
    fn small(
        &mut self,
        start: usize,
        above: &[u8; 4],
        left: &[u8; 4],
        most: f32,
    ) -> Option<([u8; 16], Vec<Square>)> {
        let stride = self.own[0].stride;
        let mut squares = Vec::with_capacity(24);
        let mut modes = [MEAN; 16];
        let right = start - stride + 16;
        let right: [u8; 4] = std::array::from_fn(|at| self.own[0].samples[right + at]);
        let mut cost = self.worth * 3.0;
        for at in 0..16 {
            let start = start + at / 4 * 4 * stride + at % 4 * 4;
            let around = around(&self.own[0], start, (at % 4 == 3).then_some(right));
            let upper = if at < 4 { above[at] } else { modes[at - 4] };
            let before = if at % 4 == 0 {
                left[at / 4]
            } else {
                modes[at - 1]
            };
            let likely = &MODES[usize::from(upper)][usize::from(before)];
            let source: [[u8; 4]; 4] = std::array::from_fn(|y| {
                let start = start + y * stride;
                std::array::from_fn(|x| self.source[0].samples[start + x])
            });
            let mut best = (f32::MAX, 0, [[0; 4]; 4], 0.0);
            for mode in 0..10u8 {
                let own = guess_small(&around, mode);
                let mut sum = 0i32;
                for (one, other) in source.iter().flatten().zip(own.iter().flatten()) {
                    let far = i32::from(*one).wrapping_sub(i32::from(*other));
                    sum = sum.wrapping_add(far.wrapping_mul(far));
                }
                if sum as f32 >= best.0 {
                    continue;
                }
                let bits = small_mode_bits(likely, mode);
                let sum = sum as f32 + self.worth * bits;
                if sum < best.0 {
                    best = (sum, mode, own, bits);
                }
            }
            let (_, mode, own, mode_bits) = best;
            modes[at] = mode;
            for (y, row) in own.iter().enumerate() {
                self.own[0].samples[start + y * stride..][..4].copy_from_slice(row);
            }
            let mut own = forward(&rest(&self.source[0], &self.own[0], start));
            let (levels, end, bits) = divide(&mut own, 0, self.steps.luma);
            squares.push(Square {
                kind: 3,
                first: 0,
                levels,
                end,
            });
            add(&own, &mut self.own[0].samples, start, stride);
            cost +=
                error(&self.source[0], &self.own[0], start, 4) + self.worth * (bits + mode_bits);
            if cost >= most {
                return None;
            }
        }
        Some((modes, squares))
    }
}

fn price(likely: u8, is_set: bool) -> f32 {
    PRICES[usize::from(if is_set {
        256 - u16::from(likely)
    } else {
        likely.max(1).into()
    })]
}
/// How many bits something takes that comes so often in 256 times.
static PRICES: std::sync::LazyLock<[f32; 257]> =
    std::sync::LazyLock::new(|| std::array::from_fn(|at| 8.0 - (at.max(1) as f32).log2()));

/// The branches of the tree of section 11.2 that lead to a mode.
fn small_mode(mode: u8) -> &'static [(u8, bool)] {
    const T: bool = true;
    const F: bool = false;
    match mode {
        0 => &[(0, F)],
        1 => &[(0, T), (1, F)],
        2 => &[(0, T), (1, T), (2, F)],
        3 => &[(0, T), (1, T), (2, T), (3, F), (4, F)],
        5 => &[(0, T), (1, T), (2, T), (3, F), (4, T), (5, F)],
        6 => &[(0, T), (1, T), (2, T), (3, F), (4, T), (5, T)],
        4 => &[(0, T), (1, T), (2, T), (3, T), (6, F)],
        7 => &[(0, T), (1, T), (2, T), (3, T), (6, T), (7, F)],
        8 => &[(0, T), (1, T), (2, T), (3, T), (6, T), (7, T), (8, F)],
        _ => &[(0, T), (1, T), (2, T), (3, T), (6, T), (7, T), (8, T)],
    }
}
fn small_mode_bits(likely: &[u8; 9], mode: u8) -> f32 {
    let path = small_mode(mode).iter();
    path.map(|(at, is_set)| price(likely[usize::from(*at)], *is_set))
        .sum()
}

/// What goes into the second partition: a branch of a token by the place of its probability, or
/// one whose probability is fixed, and whether the bit is set.
const FIXED: u16 = 0x8000;
struct Branches<F>(F);
impl<F: FnMut(u16)> Branches<F> {
    fn fixed(&mut self, likely: u8, is_set: bool) {
        self.0(FIXED | u16::from(likely) << 1 | u16::from(is_set));
    }
    /// The tokens of a small square: section 13.
    fn square(&mut self, own: &Square, context: usize) {
        let mut context = context;
        let base = |at: usize, context: usize| {
            let band = usize::from(BANDS[at]);
            ((own.kind * 8 + band) * 3 + context) * 11
        };
        let mut start = base(own.first, context);
        let add = |give: &mut F, start: usize, at: usize, is_set: bool| {
            give(((start + at) as u16) << 1 | u16::from(is_set));
        };
        if own.end == own.first {
            add(&mut self.0, start, 0, false);
            return;
        }
        add(&mut self.0, start, 0, true);
        for at in own.first..own.end {
            let level = own.levels[at];
            if level == 0 {
                add(&mut self.0, start, 1, false);
                start = base(at + 1, 0);
                continue;
            }
            add(&mut self.0, start, 1, true);
            let size = level.unsigned_abs();
            let list = &mut self.0;
            add(list, start, 2, size > 1);
            match size {
                1 => (),
                2..=4 => {
                    add(list, start, 3, false);
                    add(list, start, 4, size > 2);
                    if size > 2 {
                        add(list, start, 5, size > 3);
                    }
                }
                _ => {
                    add(list, start, 3, true);
                    let class = EXTRA
                        .iter()
                        .rposition(|(base, _)| size >= *base)
                        .unwrap_or(0);
                    add(list, start, 6, class >= 2);
                    if class < 2 {
                        add(list, start, 7, class == 1);
                    } else {
                        let high = usize::from(class >= 4);
                        add(list, start, 8, high == 1);
                        add(list, start, 9 + high, class % 2 == 1);
                    }
                    let (base, extra) = EXTRA[class];
                    for (at, likely) in extra.iter().rev().enumerate().rev() {
                        self.fixed(*likely, (size - base) >> at & 1 != 0);
                    }
                }
            }
            self.fixed(128, level < 0);
            context = if size > 1 { 2 } else { 1 };
            start = base(at + 1, context);
            if at + 1 < 16 {
                add(&mut self.0, start, 0, at + 1 < own.end);
            }
        }
    }
}

/// The step for a quality from 1 to 100, as its place in the table: section 9.6.
fn place(quality: u8) -> i32 {
    // Half of the scale is for the pictures that are fine enough for most.
    let quality = f64::from(quality.clamp(1, 100)) / 100.0;
    let share = match quality {
        ..0.75 => quality * 2.0 / 3.0,
        _ => 2.0 * quality - 1.0,
    };
    (127.0 * (1.0 - share.cbrt())).round() as i32
}

/// Give the branches of all tokens, by what is above and to the left.
fn tokens(squares: &[Large], across: usize, give: impl FnMut(u16)) {
    let mut branches = Branches(give);
    let mut above = vec![[0u8; 9]; across];
    for row in squares.chunks_exact(across) {
        let mut left = [0u8; 9];
        for (above, own) in above.iter_mut().zip(row) {
            if own.is_empty() {
                above[..8].fill(0);
                left[..8].fill(0);
                if own.mode != Mode::Small {
                    (above[8], left[8]) = (0, 0);
                }
                continue;
            }
            let has_means = usize::from(own.mode != Mode::Small);
            for (at, square) in own.squares.iter().enumerate() {
                let (up, side) = match at.checked_sub(has_means) {
                    None => (8, 8),
                    Some(at @ 0..16) => (at % 4, at / 4),
                    Some(at) => {
                        let plane = 4 + (at - 16) / 4 * 2;
                        (plane + at % 2, plane + at % 4 / 2)
                    }
                };
                branches.square(square, usize::from(above[up] + left[side]));
                let has_any = u8::from(square.end > square.first);
                (above[up], left[side]) = (has_any, has_any);
            }
        }
    }
}

/// The bits that the head of a frame has for the size of its first partition: section 9.1.
pub const ROOM: u32 = 19;
/// Write a picture whose first partition, which has the modes, has a size of so many BITS. If the
/// modes of a large picture take more, it gets the cheaper ones.
pub fn write(picture: &Picture, quality: u8, bits: u32) -> Result<Vec<u8>> {
    let mut last = Err(ENDS);
    for has_small in [true, false] {
        last = frame(picture, quality, bits, has_small);
        if last.is_ok() {
            break;
        }
    }
    last
}
fn frame(picture: &Picture, quality: u8, room: u32, has_small: bool) -> Result<Vec<u8>> {
    let (width, height) = (picture.width, picture.height);
    let mut sizes = Vec::with_capacity(4);
    for size in [width, height] {
        // Two more bits say how a reader could show it larger.
        sizes.extend_from_slice(&field(size, 14)?.to_le_bytes()[..2]);
    }
    let (across, down) = (width.div_ceil(16), height.div_ceil(16));
    let base = place(quality);
    let steps = Steps::new(base, [0; 5]);
    let step = f32::from(AC[base as usize]);
    let mut writer = Writer {
        source: planes(picture, across, down),
        own: [16, 8, 8].map(|side| Plane::new(side, across, down)),
        steps,
        worth: step * step * 0.12,
        has_small,
    };
    let mut squares = Vec::with_capacity(across * down);
    let mut above_modes = vec![[MEAN; 4]; across];
    for y in 0..down {
        let mut left_modes = [MEAN; 4];
        for (x, above) in above_modes.iter_mut().enumerate() {
            let own = writer.large(x, y, above, &left_modes);
            let small = &own.small;
            *above = [small[12], small[13], small[14], small[15]];
            left_modes = [small[3], small[7], small[11], small[15]];
            squares.push(own);
        }
        writer.own[0].extend(y * 16 + 15);
    }

    drop(writer);

    let mut counts = vec![[0u32; 2]; 4 * 8 * 3 * 11];
    tokens(&squares, across, |branch| {
        if branch & FIXED == 0 {
            let own = &mut counts[usize::from(branch >> 1)][usize::from(branch & 1)];
            *own = own.saturating_add(1);
        }
    });

    let mut bits = Bits::new();
    // The usual colors, and one segment.
    bits.number(0, 3);
    // The strength of the loop filter goes with the step.
    let level = ((step - 4.0) * 0.36).clamp(0.0, 63.0) as u32;
    bits.number(0, 1);
    bits.number(level, 6);
    bits.number(0, 3 + 1);
    // One partition for the tokens, and the same steps for all of them.
    bits.number(0, 2);
    bits.number(base as u32, 7);
    bits.number(0, 5);
    bits.number(0, 1);
    let mut likely: Tokens = TOKENS;
    let all = likely.iter_mut().flatten().flatten().flatten();
    let updates = UPDATES.iter().flatten().flatten().flatten();
    for ((own, update), [zeros, ones]) in all.zip(updates).zip(&counts) {
        let total = u64::from(*zeros) + u64::from(*ones);
        let new = (255 * u64::from(*zeros))
            .checked_div(total)
            .unwrap_or(0)
            .max(1) as u8;
        let cost =
            |likely: u8| *zeros as f32 * price(likely, false) + *ones as f32 * price(likely, true);
        let change = price(*update, true) - price(*update, false) + 8.0;
        let is_better = total > 0 && cost(*own) - cost(new) > change;
        bits.bit(*update, is_better);
        if is_better {
            *own = new;
            bits.number(new.into(), 8);
        }
    }
    let full = squares.iter().filter(|own| !own.is_empty()).count();
    let skip = (255 * full / squares.len()).max(1) as u8;
    bits.number(1, 1);
    bits.number(skip.into(), 8);
    let mut above_modes = vec![[MEAN; 4]; across];
    for row in squares.chunks_exact(across) {
        let mut left_modes = [MEAN; 4];
        for (above, own) in above_modes.iter_mut().zip(row) {
            bits.bit(skip, own.is_empty());
            bits.bit(145, own.mode != Mode::Small);
            match own.mode {
                Mode::Small => {
                    for (at, mode) in own.small.iter().enumerate() {
                        let upper = if at < 4 { above[at] } else { own.small[at - 4] };
                        let before = if at % 4 == 0 {
                            left_modes[at / 4]
                        } else {
                            own.small[at - 1]
                        };
                        let likely = &MODES[usize::from(upper)][usize::from(before)];
                        for (at, is_set) in small_mode(*mode) {
                            bits.bit(likely[usize::from(*at)], *is_set);
                        }
                    }
                }
                mode => {
                    let is_late = matches!(mode, Mode::Left | Mode::Slope);
                    bits.bit(156, is_late);
                    let likely = if is_late { 128 } else { 163 };
                    bits.bit(likely, matches!(mode, Mode::Above | Mode::Slope));
                }
            }
            bits.bit(142, own.chroma != Mode::Mean);
            if own.chroma != Mode::Mean {
                bits.bit(114, own.chroma != Mode::Above);
                if own.chroma != Mode::Above {
                    bits.bit(183, own.chroma == Mode::Slope);
                }
            }
            let small = &own.small;
            *above = [small[12], small[13], small[14], small[15]];
            left_modes = [small[3], small[7], small[11], small[15]];
        }
    }
    let first = bits.finish();
    // The head of the frame: section 9.1.
    let tag = field(first.len(), room)? << 5 | 1 << 4;
    let mut bits = Bits::new();
    let likely = likely.as_flattened().as_flattened().as_flattened();
    tokens(&squares, across, |branch| {
        let own = match branch & FIXED {
            0 => likely[usize::from(branch >> 1)],
            _ => (branch >> 1) as u8,
        };
        bits.bit(own, branch & 1 != 0);
    });
    let second = bits.finish();

    let mut out = tag.to_le_bytes()[..3].to_vec();
    out.extend([0x9d, 1, 0x2a]);
    out.extend(sizes);
    out.extend(first);
    out.extend(second);
    Ok(out)
}
