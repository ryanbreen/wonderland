//! WebP by RFC 9649: the chunks of a file, and the transparency of a lossy picture.
mod lossless;
mod lossy;
mod pack;
mod press;
mod smooth;
mod tables;
use crate::{Colors, Error, Picture, Result, Rows, Shape, ENDS};

/// The chunks behind the head of the file: section 2.3.
struct Chunks<'a> {
    bytes: &'a [u8],
}
impl<'a> Iterator for Chunks<'a> {
    /// The name of a chunk, what it has, and whether the file has all of it.
    type Item = (&'a [u8; 4], &'a [u8], bool);
    fn next(&mut self) -> Option<Self::Item> {
        let name = self.bytes.first_chunk::<4>()?;
        let length = self.bytes[4..].first_chunk::<4>()?;
        let length = u32::from_le_bytes(*length) as usize;
        let rest = &self.bytes[8..];
        let body = &rest[..length.min(rest.len())];
        self.bytes = rest.get(length + length % 2..).unwrap_or_default();
        Some((name, body, length <= rest.len()))
    }
}
fn chunks(bytes: &[u8]) -> Chunks<'_> {
    let bytes = bytes.get(12..).unwrap_or_default();
    Chunks { bytes }
}

pub fn size(bytes: &[u8]) -> Option<(usize, usize)> {
    let (name, body, _) = chunks(bytes).next()?;
    match name {
        b"VP8X" => {
            let three = |at: usize| {
                let own = body.get(at..at + 3)?;
                Some(usize::from(own[0]) | usize::from(own[1]) << 8 | usize::from(own[2]) << 16)
            };
            Some((three(4)? + 1, three(7)? + 1))
        }
        b"VP8 " => lossy::size(body),
        b"VP8L" => lossless::size(body),
        _ => None,
    }
}

pub fn read(bytes: &[u8], most: u64, rows: &mut dyn Rows) -> Result<()> {
    let mut alpha = None;
    for (name, body, is_whole) in chunks(bytes) {
        if !is_whole {
            break;
        }
        match name {
            b"VP8L" => {
                let (width, height) = lossless::size(body).ok_or(ENDS)?;
                let shape = Shape {
                    width,
                    height,
                    colors: Colors::Alpha,
                };
                rows.start(shape.check(most)?, 1)?;
                let pixels = lossless::read(&body[5..], width, height)?;
                pixels.chunks_exact(width).for_each(|row| rows.row(row));
                return Ok(());
            }
            b"VP8 " => {
                let (width, height) = lossy::size(body).ok_or(ENDS)?;
                let colors = match alpha {
                    Some(_) => Colors::Alpha,
                    None => Colors::Full,
                };
                let shape = Shape {
                    width,
                    height,
                    colors,
                };
                let shape = shape.check(most)?;
                let alpha = match alpha {
                    Some(own) => Some(unpack_alpha(own, width, height)?),
                    None => None,
                };
                let step = rows.start(shape, if alpha.is_some() { 1 } else { 2 })?;
                return lossy::read(body, alpha.as_deref(), step, rows);
            }
            b"ALPH" => alpha = Some(body),
            b"ANIM" | b"ANMF" => return Err(Error("the picture moves")),
            _ => (),
        }
    }
    Err(ENDS)
}

/// Read ALPH: section 2.7.1.2.
fn unpack_alpha(body: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
    let (flags, body) = body.split_first().ok_or(ENDS)?;
    let mut alpha = match flags & 3 {
        0 => body.get(..width * height).ok_or(ENDS)?.to_vec(),
        1 => {
            let pixels = lossless::read(body, width, height)?;
            pixels.iter().map(|pixel| pixel[1]).collect()
        }
        _ => {
            return Err(Error(
                "the transparency is packed in a way that is not known",
            ))
        }
    };
    let method = flags >> 2 & 3;
    if method == 0 {
        return Ok(alpha);
    }
    for y in 0..height {
        let (above, row) = alpha.split_at_mut(y * width);
        let row = &mut row[..width];
        let above = y.checked_sub(1).map(|y| &above[y * width..]);
        for x in 0..width {
            let guess = guess(method, x, row, above);
            row[x] = row[x].wrapping_add(guess);
        }
    }
    Ok(alpha)
}
/// What a filter expects of a value: that of its neighbors.
fn guess(method: u8, x: usize, row: &[u8], above: Option<&[u8]>) -> u8 {
    match (x, above) {
        (0, None) => 0,
        (_, None) => row[x - 1],
        (0, Some(above)) => above[0],
        (_, Some(above)) => match method {
            1 => row[x - 1],
            2 => above[x],
            _ => {
                let sum = i16::from(row[x - 1]) + i16::from(above[x]) - i16::from(above[x - 1]);
                sum.clamp(0, 255) as u8
            }
        },
    }
}

/// Write a picture, with its transparency apart if it has any.
pub fn write(picture: &Picture, quality: u8) -> Vec<u8> {
    let body = press::write(picture, quality);
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    let mut chunk = |name: &[u8; 4], body: &[u8]| {
        out.extend(name);
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out.resize(out.len() + body.len() % 2, 0);
    };
    if picture.pixels.iter().any(|pixel| pixel[3] != 255) {
        // There is transparency: section 2.7.
        let mut head = vec![0x10, 0, 0, 0];
        for size in [picture.width, picture.height] {
            head.extend_from_slice(&(size as u32 - 1).to_le_bytes()[..3]);
        }
        chunk(b"VP8X", &head);
        chunk(b"ALPH", &pack_alpha(picture));
    }
    chunk(b"VP8 ", &body);
    let length = (out.len() as u32 - 8).to_le_bytes();
    out[4..8].copy_from_slice(&length);
    out
}

fn pack_alpha(picture: &Picture) -> Vec<u8> {
    let width = picture.width;
    let alpha: Vec<u8> = picture.pixels.iter().map(|pixel| pixel[3]).collect();
    // The filter that leaves the most values that are 0 or next to it.
    let filtered = |method: u8| -> Vec<u8> {
        let mut out = Vec::with_capacity(alpha.len());
        let mut above = None;
        for row in alpha.chunks_exact(width) {
            out.extend((0..width).map(|x| match method {
                0 => row[x],
                _ => row[x].wrapping_sub(guess(method, x, row, above)),
            }));
            above = Some(row);
        }
        out
    };
    let weight = |own: &[u8]| {
        let mut counts = [0u32; 256];
        own.iter()
            .for_each(|value| counts[usize::from(*value)] += 1);
        let bits = |count: &u32| match count {
            0 => 0.0,
            _ => f64::from(*count) * (own.len() as f64 / f64::from(*count)).log2(),
        };
        counts.iter().map(bits).sum::<f64>()
    };
    let mut best = (0, filtered(0));
    let mut least = weight(&best.1);
    for method in 1..=3 {
        let own = filtered(method);
        let own_weight = weight(&own);
        if own_weight < least {
            (least, best) = (own_weight, (method, own));
        }
    }
    let mut out = vec![best.0 << 2 | 1];
    out.extend(pack::pack(&best.1, width));
    out
}
