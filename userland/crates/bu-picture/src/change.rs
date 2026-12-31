//! What a server does to a picture: make it smaller, cut it, turn it, sharpen it, and write it
//! again as the same kind.
use crate::{gif, jpeg, palette::Table, png, read, reduce::Reducer, size, webp};
use crate::{Colors, Error, Kind, Picture, Pixel, Result, TOO_LARGE};

/// The most that a picture may have in each direction afterwards, where there is a limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Any,
    /// Make it smaller until it fits.
    Resize(Option<usize>, Option<usize>),
    /// Make it smaller until one direction fits, and cut the other one on both sides.
    Crop(Option<usize>, Option<usize>),
}
#[derive(Clone, Copy, Debug)]
pub struct Change {
    pub fit: Fit,
    /// By how many degrees to turn it against the clock. Anything but 90, 180, and 270 only
    /// writes the picture again, and 0 is nothing.
    pub angle: u32,
    /// How much to sharpen it, in percent.
    pub sharpen: u32,
    /// Whether a picture with a palette keeps its transparent pixels.
    pub keeps_holes: bool,
    pub is_interlaced: bool,
    /// From 1 to 100, for the kinds that have one.
    pub quality: u8,
    /// How many pixels the picture may have.
    pub most: u64,
}

/// How large a picture becomes before it is turned and cut.
fn smaller(fit: Fit, width: usize, height: usize) -> (usize, usize) {
    let share = |size: usize, own: usize, all: usize| {
        ((size as u64 * own as u64 / all as u64) as usize).max(1)
    };
    let least = |most: Option<usize>, size: usize| most.unwrap_or(size).min(size);
    match fit {
        Fit::Any => (width, height),
        Fit::Resize(across, down) => {
            let new = least(across, width);
            let (width, height) = (new, share(height, new, width));
            let new = least(down, height);
            (share(width, new, height), new)
        }
        Fit::Crop(across, down) => {
            let (across, down) = (least(across, width), least(down, height));
            if across as u64 * height as u64 >= down as u64 * width as u64 {
                (across, share(height, across, width).max(down))
            } else {
                (share(width, down, height).max(across), down)
            }
        }
    }
}

/// Change a picture. Nothing means that it is fine as it is.
pub fn change(bytes: &[u8], how: &Change) -> Result<Option<Vec<u8>>> {
    let (kind, width, height) = size(bytes).ok_or(Error("the size of the picture is not known"))?;
    let (across, down) = match how.fit {
        Fit::Any => (None, None),
        Fit::Resize(across, down) | Fit::Crop(across, down) => (across, down),
    };
    let fits = |most: Option<usize>, size| most.is_none_or(|most| size <= most);
    if how.angle == 0 && fits(across, width) && fits(down, height) {
        return Ok(None);
    }
    if width as u64 * height as u64 > how.most {
        return Err(TOO_LARGE);
    }
    let fit = how.fit;
    let mut reducer = Reducer::new(
        |width, height| smaller(fit, width, height),
        !how.keeps_holes && is_palette(bytes, kind),
    );
    read(bytes, kind, how.most, &mut reducer)?;
    let mut picture = reducer.picture;
    if picture.pixels.len() != picture.width * picture.height {
        return Err(crate::ENDS);
    }
    turn(&mut picture, how.angle);
    if let Fit::Crop(across, down) = fit {
        crop(&mut picture, across, down);
    }
    if how.sharpen > 0 {
        sharpen(&mut picture, how.sharpen);
    }
    let most = match kind {
        Kind::Webp => 16383,
        _ => 65535,
    };
    if kind != Kind::Png && picture.width.max(picture.height) > most {
        return Err(TOO_LARGE);
    }
    let table = (picture.colors == Colors::Palette).then(|| Table::of(&picture));
    Ok(Some(match (kind, &table) {
        (Kind::Jpeg, _) => jpeg::write(&picture, how.quality, how.is_interlaced),
        (Kind::Webp, _) => webp::write(&picture, how.quality),
        (Kind::Gif, Some(table)) => gif::write(&picture, table),
        (Kind::Gif, None) => gif::write(&picture, &Table::of(&picture)),
        (Kind::Png, table) => png::write(&picture, table.as_ref(), how.is_interlaced),
    }))
}

/// Whether the holes of a picture are only a color of its palette.
fn is_palette(bytes: &[u8], kind: Kind) -> bool {
    match kind {
        Kind::Gif => true,
        Kind::Png => matches!(bytes.get(25), Some(0 | 3)),
        _ => false,
    }
}

fn turn(picture: &mut Picture, angle: u32) {
    let (width, height) = (picture.width, picture.height);
    match angle {
        180 => picture.pixels.reverse(),
        90 | 270 => {
            let mut pixels: Vec<Pixel> = vec![[0; 4]; picture.pixels.len()];
            // Small squares stay in the memory that is near.
            const SIDE: usize = 32;
            for top in (0..height).step_by(SIDE) {
                for left in (0..width).step_by(SIDE) {
                    for y in top..(top + SIDE).min(height) {
                        for x in left..(left + SIDE).min(width) {
                            let to = match angle {
                                90 => (width - 1 - x) * height + y,
                                _ => x * height + height - 1 - y,
                            };
                            pixels[to] = picture.pixels[y * width + x];
                        }
                    }
                }
            }
            (picture.width, picture.height, picture.pixels) = (height, width, pixels);
        }
        _ => (),
    }
}

fn crop(picture: &mut Picture, across: Option<usize>, down: Option<usize>) {
    let width = across.unwrap_or(picture.width).min(picture.width);
    let height = down.unwrap_or(picture.height).min(picture.height);
    if (width, height) == (picture.width, picture.height) {
        return;
    }
    let (left, top) = ((picture.width - width) / 2, (picture.height - height) / 2);
    let rows = picture.rows().skip(top).take(height);
    let pixels = rows
        .flat_map(|row| &row[left..left + width])
        .copied()
        .collect();
    (picture.width, picture.height, picture.pixels) = (width, height, pixels);
}

/// Take a quarter of PERCENT of both neighbors away from each pixel, and add as much of itself,
/// first along the rows and then along the columns.
fn sharpen(picture: &mut Picture, percent: u32) {
    let side = percent as f32 / 400.0;
    let own = 1.0 + 2.0 * side;
    let mix = |this: Pixel, one: Pixel, other: Pixel| -> Pixel {
        let mut out = this;
        for at in 0..3 {
            let sum = f32::from(one[at]) + f32::from(other[at]);
            out[at] = (f32::from(this[at]) * own - sum * side + 0.5) as u8;
        }
        out
    };
    let width = picture.width;
    for row in picture.pixels.chunks_exact_mut(width) {
        let mut before = row[0];
        for x in 0..width {
            let this = row[x];
            let after = *row.get(x + 1).unwrap_or(&this);
            row[x] = mix(this, before, after);
            before = this;
        }
    }
    let mut before = picture.pixels[..width].to_vec();
    for y in 0..picture.height {
        let (upper, lower) = picture.pixels.split_at_mut((y + 1) * width);
        let row = &mut upper[y * width..];
        for (x, (own, before)) in row.iter_mut().zip(&mut before).enumerate() {
            let this = *own;
            let after = *lower.get(x).unwrap_or(&this);
            *own = mix(this, *before, after);
            *before = this;
        }
    }
}
