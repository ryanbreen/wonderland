//! A palette of 256 colors or fewer for a picture.
use crate::{Picture, Pixel};
use std::collections::HashMap;

/// The colors, the ones that show what is behind them first, and the place of the color of each
/// pixel among them.
pub struct Table {
    pub colors: Vec<Pixel>,
    pub places: Vec<u8>,
}

/// Colors that are so much alike that they count as one, and how many pixels have them.
#[derive(Clone, Copy, Default)]
struct Bin {
    mean: [f32; 3],
    count: f32,
    /// Where it stands among all of them.
    place: u16,
}
/// Some of the bins, and how badly one color would do for all of them.
struct Group {
    start: usize,
    end: usize,
    mean: [f32; 3],
    /// The channel in which they differ the most.
    channel: usize,
    error: f32,
}
impl Group {
    fn new(bins: &[Bin], start: usize, end: usize) -> Self {
        let own = &bins[start..end];
        let count = own.iter().map(|bin| bin.count).sum::<f32>().max(1.0);
        let mean: [f32; 3] = std::array::from_fn(|at| {
            own.iter().map(|bin| bin.mean[at] * bin.count).sum::<f32>() / count
        });
        let errors: [f32; 3] = std::array::from_fn(|at| {
            let error = |bin: &Bin| (bin.mean[at] - mean[at]).powi(2) * bin.count;
            own.iter().map(error).sum()
        });
        let channel = (0..3).fold(
            0,
            |most, at| if errors[at] > errors[most] { at } else { most },
        );
        Self {
            start,
            end,
            mean,
            channel,
            // Two channels that differ a little matter less than one that differs a lot.
            error: errors[channel],
        }
    }
}

fn bin(pixel: &Pixel) -> usize {
    let [r, g, b, _] = pixel.map(|value| usize::from(value >> 3));
    r << 10 | g << 5 | b
}

impl Table {
    /// A pixel that hides less than half of what is behind it hides nothing here, and all others
    /// hide all of it.
    pub fn of(picture: &Picture) -> Self {
        Self::exactly(picture).unwrap_or_else(|| Self::nearly(picture))
    }
    /// The colors of the picture itself, if there are few enough.
    fn exactly(picture: &Picture) -> Option<Self> {
        let mut found: HashMap<Pixel, u8> = HashMap::new();
        let mut colors = Vec::new();
        let is_hole = |pixel: &Pixel| pixel[3] < 128;
        let hole = [0; 4];
        if picture.pixels.iter().any(is_hole) {
            colors.push(hole);
        }
        let mut places = Vec::with_capacity(picture.pixels.len());
        let mut last = ([0, 0, 0, 1], 0);
        for pixel in &picture.pixels {
            if *pixel != last.0 {
                let place = match is_hole(pixel) {
                    true => 0,
                    false => {
                        let color = [pixel[0], pixel[1], pixel[2], 255];
                        match found.get(&color) {
                            Some(place) => *place,
                            None => {
                                let place = u8::try_from(colors.len()).ok()?;
                                colors.push(color);
                                found.insert(color, place);
                                place
                            }
                        }
                    }
                };
                last = (*pixel, place);
            }
            places.push(last.1);
        }
        Some(Self { colors, places })
    }
    /// The bins fall into groups at the mean of the channel in which a group differs the most,
    /// always the group that is the worst, until there are enough.
    fn nearly(picture: &Picture) -> Self {
        let mut sums = vec![[0u32; 4]; 1 << 15];
        let mut has_hole = false;
        for pixel in &picture.pixels {
            if pixel[3] < 128 {
                has_hole = true;
                continue;
            }
            let sum = &mut sums[bin(pixel)];
            for (sum, value) in sum.iter_mut().zip(pixel) {
                *sum = sum.wrapping_add(u32::from(*value));
            }
            // The last one is not the opacity but the count.
            sum[3] = sum[3].wrapping_add(1).wrapping_sub(u32::from(pixel[3]));
        }
        let mut bins: Vec<Bin> = sums
            .iter()
            .enumerate()
            .filter(|(_, sum)| sum[3] > 0)
            .map(|(place, sum)| Bin {
                mean: [sum[0], sum[1], sum[2]].map(|value| value as f32 / sum[3] as f32),
                count: sum[3] as f32,
                place: place as u16,
            })
            .collect();
        let most = if has_hole { 255 } else { 256 };
        let mut groups = vec![Group::new(&bins, 0, bins.len())];
        while groups.len() < most {
            let worst = (0..groups.len()).fold(0, |worst, at| {
                if groups[at].error > groups[worst].error {
                    at
                } else {
                    worst
                }
            });
            let Group {
                start,
                end,
                mean,
                channel,
                error,
            } = groups[worst];
            if error <= 0.0 {
                break;
            }
            let own = &mut bins[start..end];
            let mut middle = 0;
            for at in 0..own.len() {
                if own[at].mean[channel] <= mean[channel] {
                    own.swap(at, middle);
                    middle += 1;
                }
            }
            if middle == 0 || middle == own.len() {
                // They are the same as far as the numbers can say.
                groups[worst].error = 0.0;
                continue;
            }
            groups[worst] = Group::new(&bins, start, start + middle);
            groups.push(Group::new(&bins, start + middle, end));
        }
        let mut colors = Vec::with_capacity(256);
        if has_hole {
            colors.push([0; 4]);
        }
        let first = colors.len();
        colors.extend(groups.iter().map(|group| {
            let [r, g, b] = group.mean.map(|value| (value + 0.5) as u8);
            [r, g, b, 255]
        }));
        // A neighbor of its own group can still be nearer to another one.
        let mut near = vec![0u8; 1 << 15];
        for bin in &bins {
            let far = |group: &Group| {
                let parts = group.mean.iter().zip(&bin.mean);
                parts
                    .map(|(one, other)| (one - other) * (one - other))
                    .sum::<f32>()
            };
            let mut best = (f32::MAX, 0);
            for (at, group) in groups.iter().enumerate() {
                let own = far(group);
                if own < best.0 {
                    best = (own, at);
                }
            }
            near[usize::from(bin.place)] = (best.1 + first) as u8;
        }
        let places = picture.pixels.iter().map(|pixel| match pixel[3] < 128 {
            true => 0,
            false => near[bin(pixel)],
        });
        Self {
            places: places.collect(),
            colors,
        }
    }
}
