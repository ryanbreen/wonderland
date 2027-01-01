//! From coefficients to samples and back: T.81 section A.3.3.
use super::{Block, Part};
use std::f32::consts::{FRAC_1_SQRT_2, PI};

type Lane = [f32; 8];
/// The cosines of 1/16 to 7/16 of half a turn.
fn cosines() -> [f32; 8] {
    std::array::from_fn(|at| (at as f32 * PI / 16.0).cos())
}

pub struct Waves {
    /// How many samples in each direction come as one.
    pub reduction: usize,
    cosines: [f32; 8],
    /// How much of each of the eight coefficients is in each sample, where four, two, or one come
    /// out of a block. The mean of two neighbors is a smaller transform of the same coefficients:
    /// cos(a - b) + cos(a + b) = 2 cos(a) cos(b).
    smaller: [[Lane; 4]; 3],
}
impl Waves {
    pub fn new() -> Self {
        // The samples of the whole block, and then the means of pairs, and of pairs of those.
        let mut whole: Vec<Lane> = (0..8)
            .map(|x| {
                std::array::from_fn(|u| {
                    let scale = if u == 0 { FRAC_1_SQRT_2 } else { 1.0 };
                    let angle = (2 * x + 1) as f32 * u as f32 * PI / 16.0;
                    0.5 * scale * angle.cos()
                })
            })
            .collect();
        let mut smaller = [[[0.0; 8]; 4]; 3];
        for own in &mut smaller {
            whole = whole
                .chunks_exact(2)
                .map(|pair| std::array::from_fn(|u| 0.5 * (pair[0][u] + pair[1][u])))
                .collect();
            own[..whole.len()].copy_from_slice(&whole);
        }
        Self {
            reduction: 1,
            cosines: cosines(),
            smaller,
        }
    }
    pub fn reduce(&mut self, reduction: usize) {
        self.reduction = reduction;
    }

    /// Eight lanes of coefficients become eight of samples. Only the first ROWS of them have
    /// anything.
    #[inline(always)]
    fn whole(&self, own: &[Lane; 8], rows: usize) -> [Lane; 8] {
        let [_, c1, c2, c3, c4, c5, c6, c7] = self.cosines.map(|value| 0.5 * value);
        let mut out = [[0.0; 8]; 8];
        let [a0, a1, a2, a3, a4, a5, a6, a7] = own;
        if rows <= 4 {
            for x in 0..8 {
                let mean = a0[x] * c4;
                let (low, high) = (a2[x] * c2, a2[x] * c6);
                let even = [mean + low, mean + high, mean - high, mean - low];
                let odd = [
                    a1[x] * c1 + a3[x] * c3,
                    a1[x] * c3 - a3[x] * c7,
                    a1[x] * c5 - a3[x] * c1,
                    a1[x] * c7 - a3[x] * c5,
                ];
                for at in 0..4 {
                    out[at][x] = even[at] + odd[at];
                    out[7 - at][x] = even[at] - odd[at];
                }
            }
            return out;
        }
        for x in 0..8 {
            let (sum, difference) = ((a0[x] + a4[x]) * c4, (a0[x] - a4[x]) * c4);
            let (low, high) = (a2[x] * c2 + a6[x] * c6, a2[x] * c6 - a6[x] * c2);
            let even = [sum + low, difference + high, difference - high, sum - low];
            let odd = [
                a1[x] * c1 + a3[x] * c3 + a5[x] * c5 + a7[x] * c7,
                a1[x] * c3 - a3[x] * c7 - a5[x] * c1 - a7[x] * c5,
                a1[x] * c5 - a3[x] * c1 + a5[x] * c7 + a7[x] * c3,
                a1[x] * c7 - a3[x] * c5 + a5[x] * c3 - a7[x] * c1,
            ];
            for at in 0..4 {
                out[at][x] = even[at] + odd[at];
                out[7 - at][x] = even[at] - odd[at];
            }
        }
        out
    }
    /// The same for SIDE lanes of samples.
    #[inline(always)]
    fn some(&self, own: &[Lane; 8], rows: usize, side: usize) -> [Lane; 8] {
        let shares = match side {
            8 => return self.whole(own, rows),
            4 => &self.smaller[0],
            2 => &self.smaller[1],
            _ => &self.smaller[2],
        };
        let mut out = [[0.0; 8]; 8];
        // The samples of the second half have the same waves as the first one from its end, but the
        // odd ones the other way up.
        for (at, shares) in shares.iter().enumerate().take(side.div_ceil(2)) {
            let mut sums = [[0.0; 8]; 2];
            for (u, (own, share)) in own.iter().zip(shares).enumerate().take(rows) {
                let sum = &mut sums[u % 2];
                for x in 0..8 {
                    sum[x] += own[x] * share;
                }
            }
            let [even, odd] = sums;
            for x in 0..8 {
                out[at][x] = even[x] + odd[x];
                if side > 1 {
                    out[side - 1 - at][x] = even[x] - odd[x];
                }
            }
        }
        out
    }

    /// Put the samples of a block into its plane. Only the first ROWS of it have anything.
    #[inline(always)]
    pub fn show(&self, own: &Block, rows: usize, part: &mut Part, place: (usize, usize)) {
        let Some(steps) = &part.steps else {
            return;
        };
        let (wide, high) = part.side;
        let stride = part.room.0 * wide;
        let start = place.1 * high * stride + place.0 * wide;
        let out = &mut part.samples[start..];
        if rows == 1 && own[1..8] == [0; 7] {
            let value = (f32::from(own[0]) * steps[0] * 0.125 + 128.5) as u8;
            for row in out.chunks_mut(stride).take(high) {
                row[..wide].fill(value);
            }
            return;
        }
        let mut lanes = [[0.0; 8]; 8];
        for (y, lane) in lanes.iter_mut().enumerate().take(rows) {
            let own: &[i16; 8] = own[y * 8..].first_chunk().unwrap_or(&[0; 8]);
            let steps: &Lane = steps[y * 8..].first_chunk().unwrap_or(&[0.0; 8]);
            for x in 0..8 {
                lane[x] = f32::from(own[x]) * steps[x];
            }
        }
        let lanes = turned(&self.some(&lanes, rows, high));
        let lanes = turned(&self.some(&lanes, 8, wide));
        if wide == 8 {
            for (row, lane) in out.chunks_mut(stride).zip(&lanes).take(high) {
                if let Some(row) = row.first_chunk_mut::<8>() {
                    for x in 0..8 {
                        // The number becomes one from 0 to 255 by itself.
                        row[x] = (lane[x] + 128.5) as u8;
                    }
                }
            }
            return;
        }
        for (row, lane) in out.chunks_mut(stride).zip(&lanes).take(high) {
            for (to, value) in row.iter_mut().zip(lane).take(wide) {
                *to = (value + 128.5) as u8;
            }
        }
    }
}

#[inline(always)]
fn turned(own: &[Lane; 8]) -> [Lane; 8] {
    let mut out = [[0.0; 8]; 8];
    for (y, lane) in own.iter().enumerate() {
        for x in 0..8 {
            out[x][y] = lane[x];
        }
    }
    out
}

/// From samples to coefficients.
pub struct Forward {
    cosines: [f32; 8],
}
impl Forward {
    pub fn new() -> Self {
        Self { cosines: cosines() }
    }
    #[inline(always)]
    fn pass(&self, own: &[Lane; 8]) -> [Lane; 8] {
        let [_, c1, c2, c3, c4, c5, c6, c7] = self.cosines.map(|value| 0.5 * value);
        let mut out = [[0.0; 8]; 8];
        for x in 0..8 {
            let sum: [f32; 4] = std::array::from_fn(|at| own[at][x] + own[7 - at][x]);
            let less: [f32; 4] = std::array::from_fn(|at| own[at][x] - own[7 - at][x]);
            let (outer, inner) = (sum[0] + sum[3], sum[1] + sum[2]);
            let (far, near) = (sum[0] - sum[3], sum[1] - sum[2]);
            out[0][x] = (outer + inner) * c4;
            out[4][x] = (outer - inner) * c4;
            out[2][x] = far * c2 + near * c6;
            out[6][x] = far * c6 - near * c2;
            let [a, b, c, d] = less;
            out[1][x] = a * c1 + b * c3 + c * c5 + d * c7;
            out[3][x] = a * c3 - b * c7 - c * c1 - d * c5;
            out[5][x] = a * c5 - b * c1 + c * c7 + d * c3;
            out[7][x] = a * c7 - b * c5 + c * c3 - d * c1;
        }
        out
    }
    #[inline(always)]
    pub fn go(&self, own: &[Lane; 8]) -> [Lane; 8] {
        turned(&self.pass(&turned(&self.pass(own))))
    }
}
