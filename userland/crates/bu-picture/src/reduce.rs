//! A picture made smaller: each new pixel is the mean of all that it covers, by their share.
use crate::{grow, Colors, Picture, Pixel, Result, Rows, Shape};

type Sum = [f32; 4];

/// How the pixels of one direction fall on the new ones: the first and the last that a new pixel
/// covers, and how much of the whole these and each of those in between are.
#[derive(Clone, Copy)]
struct Cover {
    first: usize,
    last: usize,
    shares: [f32; 3],
}
/// COUNT pixels that come STEP by STEP as their mean become SIZE.
fn covers(count: usize, step: usize, size: usize) -> Vec<Cover> {
    let scale = count as f64 / size as f64;
    let cells = count.div_ceil(step);
    (0..size)
        .map(|at| {
            let (start, end) = (at as f64 * scale, (at + 1) as f64 * scale);
            let first = (start as usize / step).min(cells - 1);
            let last = ((end - 1e-6) as usize / step).clamp(first, cells - 1);
            let share = |cell: usize| {
                let own = ((cell * step) as f64, (cell * step + step).min(count) as f64);
                ((own.1.min(end) - own.0.max(start)).max(0.0) / scale) as f32
            };
            Cover {
                first,
                last,
                shares: [share(first), (step as f64 / scale) as f32, share(last)],
            }
        })
        .collect()
}

/// Takes the rows of a picture, and has a smaller one at the end.
pub struct Reducer<F> {
    /// What the size becomes, once that of the picture is known.
    fit: F,
    is_opaque: bool,
    colors: Colors,
    across: Vec<Cover>,
    down: Vec<Cover>,
    /// The rows that came, and the new row that is on its way.
    y: usize,
    at: usize,
    sums: Vec<Sum>,
    line: Vec<Sum>,
    pub picture: Picture,
}
impl<F: Fn(usize, usize) -> (usize, usize)> Reducer<F> {
    /// OPAQUE pixels hide all that is behind them, whatever they say.
    pub fn new(fit: F, is_opaque: bool) -> Self {
        Self {
            fit,
            is_opaque,
            colors: Colors::Full,
            across: Vec::new(),
            down: Vec::new(),
            y: 0,
            at: 0,
            sums: Vec::new(),
            line: Vec::new(),
            picture: Picture::empty(),
        }
    }
    fn finish_row(&mut self) {
        let has_alpha = self.colors != Colors::Full;
        let whole = self.picture.width * self.picture.height;
        grow(&mut self.picture.pixels, self.sums.len(), whole);
        self.picture.pixels.extend(self.sums.iter_mut().map(|sum| {
            let own = std::mem::take(sum);
            let mut pixel = own.map(|value| (value + 0.5) as u8);
            if has_alpha {
                // The colors were weighted with what each pixel hides.
                let scale = if own[3] > 0.0 { 255.0 / own[3] } else { 0.0 };
                for (to, value) in pixel.iter_mut().zip(&own[..3]) {
                    *to = (value * scale + 0.5) as u8;
                }
            }
            pixel
        }));
    }
}
impl<F: Fn(usize, usize) -> (usize, usize)> Rows for Reducer<F> {
    fn start(&mut self, shape: Shape, most: usize) -> Result<usize> {
        let (width, height) = (self.fit)(shape.width, shape.height);
        self.colors = match self.is_opaque {
            true => Colors::Full,
            false => shape.colors,
        };
        // A mean of a mean is the same where the pixels do not fall between two new ones, and
        // nearly so where a new one covers several.
        let suits = |step: &usize| {
            let own = |count: usize, size: usize| count >= 2 * step * size || count == step * size;
            *step <= most && own(shape.width, width) && own(shape.height, height)
        };
        let step = [8, 4, 2].into_iter().find(suits).unwrap_or(1);
        self.across = covers(shape.width, step, width);
        self.down = covers(shape.height, step, height);
        self.sums = vec![[0.0; 4]; width];
        self.line = vec![[0.0; 4]; width];
        self.picture = Picture {
            width,
            height,
            colors: shape.colors,
            pixels: Vec::new(),
        };
        Ok(step)
    }
    fn row(&mut self, pixels: &[Pixel]) {
        if self.colors == Colors::Full {
            mean(&self.across, pixels, &mut self.line, |pixel| {
                [pixel[0], pixel[1], pixel[2], 255].map(f32::from)
            });
        } else {
            mean(&self.across, pixels, &mut self.line, |pixel| {
                let [r, g, b, a] = pixel.map(f32::from);
                let share = a * (1.0 / 255.0);
                [r * share, g * share, b * share, a]
            });
        }
        let y = self.y;
        self.y += 1;
        while let Some(own) = self.down.get(self.at).copied() {
            if y < own.first {
                break;
            }
            let share = match (y == own.first, y == own.last) {
                (true, _) => own.shares[0],
                (_, true) => own.shares[2],
                _ => own.shares[1],
            };
            for (sum, own) in self.sums.iter_mut().zip(&self.line) {
                for at in 0..4 {
                    sum[at] += own[at] * share;
                }
            }
            if y < own.last {
                break;
            }
            self.finish_row();
            self.at += 1;
            // The row that comes next can begin in this one.
        }
    }
}

#[inline(always)]
fn mean(covers: &[Cover], pixels: &[Pixel], line: &mut [Sum], value: impl Fn(&Pixel) -> Sum) {
    for (to, own) in line.iter_mut().zip(covers) {
        let pixels = &pixels[own.first..=own.last];
        let mut sum = value(&pixels[0]).map(|value| value * own.shares[0]);
        if let [_, middle @ .., last] = pixels {
            for pixel in middle {
                let pixel = value(pixel);
                for at in 0..4 {
                    sum[at] += pixel[at] * own.shares[1];
                }
            }
            let last = value(last);
            for at in 0..4 {
                sum[at] += last[at] * own.shares[2];
            }
        }
        *to = sum;
    }
}
