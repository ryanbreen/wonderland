//! GIF by the version 89a of its specification. Of a moving picture, the first one is read.
use crate::{palette::Table, two_little, Colors, Error, Picture, Pixel, Result, Rows, Shape, ENDS};

/// A code is a string: the code of all but its last byte, and that. Codes have 12 bits at most.
const MOST: usize = 4096;
const NONE: u16 = u16::MAX;

pub fn size(bytes: &[u8]) -> Option<(usize, usize)> {
    Some((two_little(bytes, 6)?, two_little(bytes, 8)?))
}

fn colors(bytes: &[u8], at: &mut usize, flags: u8) -> Result<Vec<Pixel>> {
    if flags & 0x80 == 0 {
        return Ok(Vec::new());
    }
    let count = 3 * (2usize << (flags & 7));
    let body = bytes.get(*at..*at + count).ok_or(ENDS)?;
    *at += count;
    Ok(body
        .chunks_exact(3)
        .map(|own| [own[0], own[1], own[2], 255])
        .collect())
}

pub fn read(bytes: &[u8], most: u64, rows: &mut dyn Rows) -> Result<()> {
    let (width, height) = size(bytes).ok_or(ENDS)?;
    let flags = *bytes.get(10).ok_or(ENDS)?;
    let shape = Shape {
        width,
        height,
        colors: Colors::Palette,
    };
    let shape = shape.check(most)?;
    let mut at = 13;
    let all = colors(bytes, &mut at, flags)?;
    let mut hole = None;
    loop {
        match *bytes.get(at).ok_or(ENDS)? {
            // An extension. Of these, only the one about the next picture matters here.
            0x21 => {
                let label = *bytes.get(at + 1).ok_or(ENDS)?;
                at += 2;
                let first = at;
                while let Some(count @ 1..) = bytes.get(at) {
                    at += usize::from(*count) + 1;
                }
                at += 1;
                if label == 0xf9 {
                    let body = bytes.get(first + 1..first + 5).ok_or(ENDS)?;
                    hole = (body[0] & 1 != 0).then_some(body[3]);
                }
            }
            0x2c => break,
            _ => return Err(Error("the file has no picture")),
        }
    }
    let place: Option<Vec<usize>> = [1, 3, 5, 7]
        .iter()
        .map(|own| two_little(bytes, at + own))
        .collect();
    let place = place.ok_or(ENDS)?;
    let [left, top, wide, high] = place[..] else {
        return Err(ENDS);
    };
    let flags = *bytes.get(at + 9).ok_or(ENDS)?;
    at += 10;
    let own = colors(bytes, &mut at, flags)?;
    let mut palette = if own.is_empty() { all } else { own };
    // An index without a color is black.
    palette.resize(256, [0, 0, 0, 255]);
    if let Some(hole) = hole {
        palette[usize::from(hole)][3] = 0;
    }
    if wide as u64 * high as u64 > most.min(1 << 32) {
        return Err(crate::TOO_LARGE);
    }
    let places = unpack(bytes, at, wide * high)?;
    rows.start(shape, 1)?;
    let is_interlaced = flags & 0x40 != 0;
    // The four passes of appendix E one behind the other: where each row of the picture is.
    let order: Vec<usize> = match is_interlaced {
        true => {
            let mut order = vec![0; high];
            let passes = [(0, 8), (4, 8), (2, 4), (1, 2)];
            let rows = passes
                .iter()
                .flat_map(|(first, step)| (*first..high).step_by(*step));
            for (at, y) in rows.enumerate() {
                order[y] = at;
            }
            order
        }
        false => (0..high).collect(),
    };
    // What the picture does not cover shows what is behind it.
    let around = [0, 0, 0, 0];
    let mut line = vec![around; width];
    for y in 0..height {
        line.fill(around);
        if let Some(own) = y.checked_sub(top).and_then(|y| order.get(y)) {
            let own = places.get(own * wide..).unwrap_or_default();
            let to = line.get_mut(left..).unwrap_or_default();
            for (to, own) in to.iter_mut().zip(own.iter().take(wide)) {
                *to = palette[usize::from(*own)];
            }
        }
        rows.row(&line);
    }
    Ok(())
}

/// Unpack up to COUNT bytes: appendix F. A file that ends early gives what it has.
fn unpack(bytes: &[u8], mut at: usize, count: usize) -> Result<Vec<u8>> {
    let first = u32::from(*bytes.get(at).ok_or(ENDS)?);
    if !(1..=11).contains(&first) {
        return Err(Error("the codes of the picture have no usable size"));
    }
    at += 1;
    let (clear, end) = (1usize << first, (1usize << first) + 1);
    let mut data = Vec::new();
    while let Some(length @ 1..) = bytes.get(at) {
        let next = at + 1 + usize::from(*length);
        data.extend_from_slice(&bytes[at + 1..next.min(bytes.len())]);
        at = next;
    }
    let mut out: Vec<u8> = Vec::with_capacity(count.min(data.len().saturating_mul(16)));
    // Where the string of each code stands in what came out, and how long it is.
    let mut strings = vec![(0usize, 0u32); MOST];
    let (mut free, mut size) = (end + 1, first + 1);
    let mut last: Option<(usize, u32)> = None;
    let (mut hold, mut held) = (0u64, 0u32);
    let mut data = data.iter();
    while out.len() < count {
        while held < size {
            let Some(byte) = data.next() else {
                return Ok(out);
            };
            hold |= u64::from(*byte) << held;
            held += 8;
        }
        let code = (hold & ((1 << size) - 1)) as usize;
        hold >>= size;
        held -= size;
        if code == clear {
            (free, size, last) = (end + 1, first + 1, None);
            continue;
        }
        if code == end {
            break;
        }
        let start = out.len();
        let length = if code < clear {
            out.push(code as u8);
            1
        } else {
            // The code that is about to be made is the last string and its own first byte.
            let (from, length) = match last {
                Some((from, length)) if code == free => (from, length + 1),
                _ if code < free => strings[code],
                _ => return Ok(out),
            };
            let length = length.min((count - start) as u32);
            copy(&mut out, from, length as usize);
            length
        };
        if let Some((from, length)) = last {
            if free < MOST {
                strings[free] = (from, length + 1);
                free += 1;
                if free == 1 << size && size < 12 {
                    size += 1;
                }
            }
        }
        last = Some((start, length));
    }
    Ok(out)
}
fn copy(out: &mut Vec<u8>, from: usize, length: usize) {
    if from + length <= out.len() {
        out.extend_from_within(from..from + length);
    } else {
        for at in from..from + length {
            out.push(out[at]);
        }
    }
}

/// Write a picture of one frame.
pub fn write(picture: &Picture, table: &Table) -> Vec<u8> {
    let has_hole = table.colors.first().is_some_and(|color| color[3] == 0);
    let bits = table
        .colors
        .len()
        .max(2)
        .next_power_of_two()
        .trailing_zeros();
    let mut out = if has_hole { *b"GIF89a" } else { *b"GIF87a" }.to_vec();
    let size = [picture.width, picture.height].map(|size| (size as u16).to_le_bytes());
    out.extend(size.concat());
    out.extend([0xf0 | (bits - 1) as u8, 0, 0]);
    let colors = table.colors.iter().chain(std::iter::repeat(&[0; 4]));
    out.extend(
        colors
            .take(1 << bits)
            .flat_map(|color| [color[0], color[1], color[2]]),
    );
    if has_hole {
        out.extend([0x21, 0xf9, 4, 1, 0, 0, 0, 0]);
    }
    out.extend([0x2c, 0, 0, 0, 0]);
    out.extend(size.concat());
    out.push(0);
    pack(&table.places, bits.max(2), &mut out);
    out.push(0x3b);
    out
}

fn pack(places: &[u8], first: u32, out: &mut Vec<u8>) {
    out.push(first as u8);
    let (clear, end) = (1u32 << first, (1u32 << first) + 1);
    let mut data = Vec::new();
    let (mut hold, mut held) = (0u64, 0u32);
    let mut put = |code: u32, size: u32| {
        hold |= u64::from(code) << held;
        held += size;
        while held >= 8 {
            data.push(hold as u8);
            hold >>= 8;
            held -= 8;
        }
    };
    // For each string and the byte behind it, the string that they make.
    let mut next = vec![NONE; MOST << 8];
    let (mut free, mut size) = (end + 1, first + 1);
    put(clear, size);
    let mut string = None;
    for byte in places {
        let Some(own) = string.replace(u32::from(*byte)) else {
            continue;
        };
        let longer = &mut next[(own as usize) << 8 | usize::from(*byte)];
        if *longer != NONE {
            string = Some(u32::from(*longer));
            continue;
        }
        put(own, size);
        if free < MOST as u32 {
            *longer = free as u16;
            // The reader is one code behind.
            if free == 1 << size {
                size += 1;
            }
            free += 1;
        } else {
            put(clear, size);
            next.fill(NONE);
            (free, size) = (end + 1, first + 1);
        }
    }
    if let Some(own) = string {
        put(own, size);
        // The reader makes one more code of the last two strings.
        if free == 1 << size && size < 12 {
            size += 1;
        }
    }
    put(end, size);
    put(0, 7);
    for part in data.chunks(255) {
        out.push(part.len() as u8);
        out.extend_from_slice(part);
    }
    out.push(0);
}
