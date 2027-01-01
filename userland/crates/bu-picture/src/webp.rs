//! WebP by RFC 9649: the chunks of a file, and the transparency of a lossy picture. Of a moving
//! picture, the first one is read.
mod lossless;
mod lossy;
pub mod pack;
pub mod press;
mod smooth;
mod tables;
use crate::{field, Colors, Error, Picture, Pixel, Result, Rows, Shape, ENDS};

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
fn three(body: &[u8], at: usize) -> Option<usize> {
    let own = body.get(at..at + 3)?;
    Some(usize::from(own[0]) | usize::from(own[1]) << 8 | usize::from(own[2]) << 16)
}

pub fn size(bytes: &[u8]) -> Option<(usize, usize)> {
    let (name, body, _) = chunks(bytes).next()?;
    match name {
        b"VP8X" => Some((three(body, 4)? + 1, three(body, 7)? + 1)),
        b"VP8 " => lossy::size(body),
        b"VP8L" => lossless::size(body),
        _ => None,
    }
}

/// How much memory it takes to read a picture. `read` takes none that has another size.
pub fn need(bytes: &[u8]) -> u64 {
    let count = size(bytes).map_or(0, |(width, height)| width as u64 * height as u64);
    // The planes of a lossy picture without transparency, or the pixels of a lossless one before
    // and after its indexes became colors.
    let is_lossy = chunks(bytes)
        .next()
        .is_some_and(|(name, ..)| name == b"VP8 ");
    count * if is_lossy { 2 } else { 8 }
}

/// Puts the first picture of a moving one into its place. What it leaves of the whole is clear:
/// section 2.7.1.1.
struct Placed<'a> {
    rows: &'a mut dyn Rows,
    most: u64,
    whole: (usize, usize),
    /// The left end, the top, the width, and the height.
    place: [usize; 4],
    line: Vec<Pixel>,
}
impl Placed<'_> {
    fn covers(&self) -> bool {
        self.whole == (self.place[2], self.place[3])
    }
    fn clear(&mut self, count: usize) {
        self.line.fill([0; 4]);
        (0..count).for_each(|_| self.rows.row(&self.line));
    }
}
impl Rows for Placed<'_> {
    fn start(&mut self, shape: Shape, most: usize) -> Result<usize> {
        let (width, height) = self.whole;
        let top = self.place[1];
        if self.covers() {
            return self.rows.start(shape, most);
        }
        let shape = Shape {
            width,
            height,
            colors: Colors::Alpha,
        };
        self.rows.start(shape.check(self.most)?, 1)?;
        self.line = vec![[0; 4]; width];
        self.clear(top);
        Ok(1)
    }
    fn row(&mut self, pixels: &[Pixel]) {
        if self.covers() {
            return self.rows.row(pixels);
        }
        self.line[self.place[0]..][..pixels.len()].copy_from_slice(pixels);
        self.rows.row(&self.line);
    }
}
const BROKEN: Error = Error("the picture is damaged");

pub fn read(bytes: &[u8], most: u64, rows: &mut dyn Rows) -> Result<()> {
    let whole = size(bytes).ok_or(ENDS)?;
    let mut all = chunks(bytes);
    // Only behind this head can there be several pictures: section 2.7.
    let can_move = all.next().is_some_and(|(name, ..)| name == b"VP8X");
    let first = all.find(|(name, ..)| can_move && *name == b"ANMF");
    let Some((_, body, is_whole)) = first else {
        return still(chunks(bytes), whole, most, rows);
    };
    if !is_whole || body.len() < 16 {
        return Err(ENDS);
    }
    let own = |at: usize| three(body, at).ok_or(ENDS);
    let place = [own(0)? * 2, own(3)? * 2, own(6)? + 1, own(9)? + 1];
    let [left, top, wide, high] = place;
    if left + wide > whole.0 || top + high > whole.1 {
        return Err(BROKEN);
    }
    let mut placed = Placed {
        rows,
        most,
        whole,
        place,
        line: Vec::new(),
    };
    let own = Chunks { bytes: &body[16..] };
    still(own, (wide, high), most, &mut placed)?;
    if !placed.covers() {
        placed.clear(whole.1 - top - high);
    }
    Ok(())
}

/// Read a picture of this size. One of another size is not what the file said before it.
fn still(chunks: Chunks<'_>, size: (usize, usize), most: u64, rows: &mut dyn Rows) -> Result<()> {
    let mut alpha = None;
    for (name, body, is_whole) in chunks {
        if !is_whole {
            break;
        }
        match name {
            b"VP8L" => {
                let (width, height) = lossless::size(body).ok_or(ENDS)?;
                if (width, height) != size {
                    return Err(BROKEN);
                }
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
                if (width, height) != size {
                    return Err(BROKEN);
                }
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
                // The modes of a square take two bits at least: section 11.2 of RFC 6386.
                if width.div_ceil(16) * height.div_ceil(16) / 4 > body.len() {
                    return Err(ENDS);
                }
                let alpha = match alpha {
                    Some(own) => Some(unpack_alpha(own, width, height)?),
                    None => None,
                };
                let step = rows.start(shape, if alpha.is_some() { 1 } else { 2 })?;
                return lossy::read(body, alpha.as_deref(), step, rows);
            }
            b"ALPH" => alpha = Some(body),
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
pub fn write(picture: &Picture, quality: u8) -> Result<Vec<u8>> {
    let body = press::write(picture, quality, press::ROOM)?;
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    let mut chunk = |name: &[u8; 4], body: &[u8]| -> Result<()> {
        out.extend(name);
        out.extend(field(body.len(), 32)?.to_le_bytes());
        out.extend(body);
        out.resize(out.len() + body.len() % 2, 0);
        Ok(())
    };
    if picture.pixels.iter().any(|pixel| pixel[3] != 255) {
        // There is transparency: section 2.7.
        let mut head = vec![0x10, 0, 0, 0];
        for size in [picture.width, picture.height] {
            head.extend_from_slice(&field(size - 1, 24)?.to_le_bytes()[..3]);
        }
        chunk(b"VP8X", &head)?;
        chunk(b"ALPH", &pack_alpha(picture))?;
    }
    chunk(b"VP8 ", &body)?;
    let length = field(out.len() - 8, 32)?.to_le_bytes();
    out[4..8].copy_from_slice(&length);
    Ok(out)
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
