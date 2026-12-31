//! A palette of 256 colors or fewer for a picture.
use crate::{Picture, Pixel};
use std::collections::HashMap;

/// The colors, the ones that show what is behind them first, and the place of the color of each
/// pixel among them.
pub struct Table {
    pub colors: Vec<Pixel>,
    pub places: Vec<u8>,
}

/// Colors that are so much alike that they count as one, and how many pixels have them. The first
/// three channels are weighted with the fourth, which is how much a pixel hides.
#[derive(Clone, Copy, Default)]
struct Bin {
    mean: [f32; 4],
    count: f32,
    /// Where it stands among all of them.
    place: usize,
}
/// Some of the bins, and how badly one color would do for all of them.
struct Group {
    start: usize,
    end: usize,
    mean: [f32; 4],
    /// The channel in which they differ the most.
    channel: usize,
    error: f32,
}
impl Group {
    fn new(bins: &[Bin], start: usize, end: usize) -> Self {
        let own = &bins[start..end];
        let count = own.iter().map(|bin| bin.count).sum::<f32>().max(1.0);
        let mean: [f32; 4] = std::array::from_fn(|at| {
            own.iter().map(|bin| bin.mean[at] * bin.count).sum::<f32>() / count
        });
        let errors: [f32; 4] = std::array::from_fn(|at| {
            let error = |bin: &Bin| (bin.mean[at] - mean[at]).powi(2) * bin.count;
            own.iter().map(error).sum()
        });
        let channel = (0..4).fold(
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
    fn color(&self) -> Pixel {
        let [r, g, b, a] = self.mean;
        let hides = (a + 0.5) as u8;
        match hides {
            0 => [0; 4],
            255 => [r, g, b, a].map(|value| (value + 0.5) as u8),
            _ => {
                let [r, g, b] = [r, g, b].map(|value| (value * 255.0 / a + 0.5) as u8);
                [r, g, b, hides]
            }
        }
    }
}

/// The place of what hides nothing, and of the first color that hides a part.
const CLEAR: usize = 1 << 15;
/// How many bins there can be.
const BINS: usize = 17 << 15 | 1;
/// Colors that hide all come first, and then those that hide a part, in fifteen steps.
fn bin([r, g, b, a]: Pixel) -> usize {
    let color = |r: u8, g: u8, b: u8| {
        usize::from(r >> 3) << 10 | usize::from(g >> 3) << 5 | usize::from(b >> 3)
    };
    match a {
        255 => color(r, g, b),
        0 => CLEAR,
        _ => {
            let share = |value: u8| (u16::from(value) * u16::from(a) / 255) as u8;
            let step = usize::from(a >> 4) + 1;
            (step << 15 | color(share(r), share(g), share(b))) + 1
        }
    }
}

impl Table {
    /// How many bytes it takes to find the colors of so many pixels, beside the places.
    pub fn need(count: u64) -> u64 {
        if count <= 256 {
            // Each pixel can have a color of its own, so there is nothing to choose.
            return 1 << 13;
        }
        let own = size_of::<([u64; 4], u64, usize)>() + size_of::<Bin>();
        (BINS * size_of::<u32>()) as u64 + count.min(BINS as u64) * own as u64
    }
    /// Where the format has no more, IS_HARD, and a pixel that hides less than half of what is
    /// behind it hides nothing, and all others hide all of it.
    pub fn of(picture: &Picture, is_hard: bool) -> Self {
        let own = |pixel: &Pixel| match (pixel[3], is_hard) {
            (0, _) | (..128, true) => [0; 4],
            (_, true) => [pixel[0], pixel[1], pixel[2], 255],
            _ => *pixel,
        };
        let mut table = Self::exactly(picture, own).unwrap_or_else(|| Self::nearly(picture, own));
        // Those that show what is behind them go to the front.
        let hides = |place: &usize| table.colors[*place][3] == 255;
        let count = table.colors.len();
        let order = (0..count).filter(|place| !hides(place));
        let order: Vec<usize> = order.chain((0..count).filter(hides)).collect();
        if order.iter().enumerate().any(|(at, place)| at != *place) {
            let mut new = [0u8; 256];
            for (at, place) in (0u8..=255).zip(&order) {
                new[*place] = at;
            }
            for place in &mut table.places {
                *place = new[usize::from(*place)];
            }
            table.colors = order.iter().map(|place| table.colors[*place]).collect();
        }
        table
    }
    /// The colors of the picture itself, if there are few enough.
    fn exactly(picture: &Picture, own: impl Fn(&Pixel) -> Pixel) -> Option<Self> {
        let mut found: HashMap<Pixel, u8> = HashMap::new();
        let mut colors = Vec::new();
        let mut places = Vec::with_capacity(picture.pixels.len());
        let mut last: Option<(Pixel, u8)> = None;
        for pixel in &picture.pixels {
            let place = match last {
                Some((before, place)) if before == *pixel => place,
                _ => {
                    let color = own(pixel);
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
            last = Some((*pixel, place));
            places.push(place);
        }
        Some(Self { colors, places })
    }
    /// The bins fall into groups at the mean of the channel in which a group differs the most,
    /// always the group that is the worst, until there are enough.
    fn nearly(picture: &Picture, own: impl Fn(&Pixel) -> Pixel) -> Self {
        // Which of the sums each bin has.
        let mut near = vec![0; BINS];
        for pixel in &picture.pixels {
            near[bin(own(pixel))] = u32::MAX;
        }
        let count = near.iter().filter(|place| **place != 0).count();
        let mut sums: Vec<([u64; 4], u64, usize)> = Vec::with_capacity(count);
        for pixel in &picture.pixels {
            let pixel = own(pixel);
            let place = &mut near[bin(pixel)];
            if *place == u32::MAX {
                *place = sums.len() as u32;
                sums.push(([0; 4], 0, bin(pixel)));
            }
            let (sum, count, _) = &mut sums[*place as usize];
            let [r, g, b, a] = pixel.map(u64::from);
            for (sum, value) in sum.iter_mut().zip([r * a, g * a, b * a, a * 255]) {
                *sum = sum.wrapping_add(value);
            }
            *count = count.wrapping_add(1);
        }
        sums.sort_unstable_by_key(|(.., place)| *place);
        let mut bins: Vec<Bin> = sums
            .iter()
            .map(|(sum, count, place)| Bin {
                mean: sum.map(|value| (value as f64 / (*count as f64 * 255.0)) as f32),
                count: *count as f32,
                place: *place,
            })
            .collect();
        // What hides all of it, what hides nothing, and what is in between never share a color.
        let full = bins.partition_point(|bin| bin.place < CLEAR);
        let clear = bins.partition_point(|bin| bin.place <= CLEAR);
        let mut groups: Vec<Group> = [(0, full), (full, clear), (clear, bins.len())]
            .into_iter()
            .filter(|(start, end)| start < end)
            .map(|(start, end)| Group::new(&bins, start, end))
            .collect();
        while groups.len() < 256 {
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
        let colors: Vec<Pixel> = groups.iter().map(Group::color).collect();
        // A neighbor of its own group can still be nearer to another one of the same kind.
        for bin in &bins {
            let far = |group: &Group| {
                let parts = group.mean.iter().zip(&bin.mean);
                parts
                    .map(|(one, other)| (one - other) * (one - other))
                    .sum::<f32>()
            };
            let mut best = (f32::MAX, 0);
            for (at, (group, color)) in groups.iter().zip(&colors).enumerate() {
                if (color[3] == 255) != (bin.place < CLEAR) {
                    continue;
                }
                let own = far(group);
                if own < best.0 {
                    best = (own, at);
                }
            }
            near[bin.place] = best.1 as u32;
        }
        let places = picture
            .pixels
            .iter()
            .map(|pixel| near[bin(own(pixel))] as u8);
        Self {
            places: places.collect(),
            colors,
        }
    }
}
