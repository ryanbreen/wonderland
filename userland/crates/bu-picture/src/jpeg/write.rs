//! Writing JPEG: T.81 annexes B, F, and G, and T.871 for the colors.
use super::{wave::Forward, Block, NOTHING, ZIGZAG};
use crate::{
    codes::{lengths, places},
    field, Picture, Result,
};

/// Tables K.1 and K.2: the steps that annex K gives as an example. They are those of quality 50.
const STEPS: [[u8; 64]; 2] = [
    [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69,
        56, 14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81,
        104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
    ],
    [
        17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99,
        99, 47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    ],
];
/// The steps for a quality from 1 to 100. The scale is the one that all programs use, so that a
/// number means the same everywhere.
fn steps(quality: u8) -> [[u8; 64]; 2] {
    let quality = u32::from(quality.clamp(1, 100));
    let percent = match quality {
        ..50 => 5000 / quality,
        _ => 200 - 2 * quality,
    };
    STEPS
        .map(|table| table.map(|step| ((u32::from(step) * percent + 50) / 100).clamp(1, 255) as u8))
}

/// One of the planes, as blocks of coefficients that are divided by their steps.
struct Part {
    /// How many blocks have something to show, and how many there are in a row.
    blocks: (usize, usize),
    row: usize,
    waves: Vec<Block>,
}

pub fn write(picture: &Picture, quality: u8, is_progressive: bool) -> Result<Vec<u8>> {
    let [_, _, high, low] = field(picture.height, 16)?.to_be_bytes();
    let [_, _, wide, narrow] = field(picture.width, 16)?.to_be_bytes();
    let steps = steps(quality);
    // From here on the colors are as fine as the brightness.
    let is_fine = quality >= 90;
    let parts = parts(picture, &steps, is_fine);
    let ratio = if is_fine { 1 } else { 2 };
    let mut out = vec![0xff, 0xd8];
    // JFIF 1.01, with square pixels and no small picture.
    segment(&mut out, 0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0")?;
    for (at, steps) in (0u8..).zip(&steps) {
        let zigzag = ZIGZAG.iter().map(|place| steps[usize::from(*place)]);
        let body: Vec<u8> = std::iter::once(at).chain(zigzag).collect();
        segment(&mut out, 0xdb, &body)?;
    }
    let luma = if is_fine { 0x11 } else { 0x22 };
    let frame = [
        8, high, low, wide, narrow, 3, 1, luma, 0, 2, 0x11, 1, 3, 0x11, 1,
    ];
    segment(&mut out, if is_progressive { 0xc2 } else { 0xc0 }, &frame)?;
    if is_progressive {
        scan(&mut out, &parts, &[0, 1, 2], (0, 0), ratio, true)?;
        for (part, first, last) in [(0, 1, 5), (1, 1, 63), (2, 1, 63), (0, 6, 63)] {
            scan(&mut out, &parts, &[part], (first, last), ratio, true)?;
        }
    } else {
        scan(&mut out, &parts, &[0, 1, 2], (0, 63), ratio, false)?;
    }
    out.extend([0xff, 0xd9]);
    Ok(out)
}

fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) -> Result<()> {
    out.extend([0xff, marker]);
    out.extend_from_slice(&field(body.len() + 2, 16)?.to_be_bytes()[2..]);
    out.extend(body);
    Ok(())
}

fn parts(picture: &Picture, steps: &[[u8; 64]; 2], is_fine: bool) -> [Part; 3] {
    let (width, height) = (picture.width, picture.height);
    let side = if is_fine { 8 } else { 16 };
    let units = (width.div_ceil(side), height.div_ceil(side));
    let ratio = side / 8;
    let new = |ratio: usize, blocks| Part {
        blocks,
        row: units.0 * ratio,
        waves: Vec::with_capacity(units.0 * units.1 * ratio * ratio),
    };
    let own = |size: usize| size.div_ceil(ratio).div_ceil(8);
    let small = (own(width), own(height));
    let mut parts = [
        new(ratio, (width.div_ceil(8), height.div_ceil(8))),
        new(1, small),
        new(1, small),
    ];
    let forward = Forward::new();
    let shares = steps.map(|steps| steps.map(|step| 1.0 / f32::from(step)));
    // The samples of a row of units, with the last ones repeated up to its end.
    let stride = units.0 * side;
    let mut lines: [Vec<f32>; 3] = std::array::from_fn(|_| vec![0.0; stride * side]);
    let half = stride / 2;
    let mut halves: [Vec<f32>; 2] = std::array::from_fn(|_| vec![0.0; half * 8]);
    for unit in 0..units.1 {
        for y in 0..side {
            let row = &picture.pixels[(unit * side + y).min(height - 1) * width..][..width];
            let [luma, blue, red] = lines
                .each_mut()
                .map(|line| &mut line[y * stride..][..stride]);
            let to = luma.iter_mut().zip(blue.iter_mut()).zip(red.iter_mut());
            for (((luma, blue), red), pixel) in to.zip(row) {
                let [r, g, b, _] = pixel.map(f32::from);
                *luma = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                *blue = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
                *red = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
            }
            for line in [luma, blue, red] {
                let last = line[width - 1];
                line[width..].fill(last);
            }
        }
        plane(&mut parts[0], &lines[0], stride, side, &forward, &shares[0]);
        if is_fine {
            plane(&mut parts[1], &lines[1], stride, 8, &forward, &shares[1]);
            plane(&mut parts[2], &lines[2], stride, 8, &forward, &shares[1]);
            continue;
        }
        for (to, from) in halves.iter_mut().zip(&lines[1..]) {
            for (y, to) in to.chunks_exact_mut(half).enumerate() {
                let (upper, lower) = from[2 * y * stride..][..2 * stride].split_at(stride);
                let pairs = upper.chunks_exact(2).zip(lower.chunks_exact(2));
                for (to, (upper, lower)) in to.iter_mut().zip(pairs) {
                    *to = 0.25 * (upper[0] + upper[1] + lower[0] + lower[1]);
                }
            }
        }
        plane(&mut parts[1], &halves[0], half, 8, &forward, &shares[1]);
        plane(&mut parts[2], &halves[1], half, 8, &forward, &shares[1]);
    }
    parts
}

fn plane(
    part: &mut Part,
    line: &[f32],
    stride: usize,
    height: usize,
    forward: &Forward,
    shares: &[f32; 64],
) {
    for top in (0..height).step_by(8) {
        for left in (0..stride).step_by(8) {
            let lanes: [[f32; 8]; 8] = std::array::from_fn(|y| {
                let row = line[(top + y) * stride + left..].first_chunk::<8>();
                *row.unwrap_or(&[0.0; 8])
            });
            let lanes = forward.go(&lanes);
            let mut own = NOTHING;
            for (y, lane) in lanes.iter().enumerate() {
                for (x, value) in lane.iter().enumerate() {
                    let value = value * shares[y * 8 + x];
                    // To the nearest number, also below 0.
                    own[y * 8 + x] = (value + f32::copysign(0.5, value)) as i16;
                }
            }
            part.waves.push(own);
        }
    }
}

/// A symbol: the table that has its code, itself, and the bits behind it with their count.
type Symbol = (usize, u8, u32, u16);
/// A number with its sign: how many bits it has, and these. Those below 0 are one less.
fn number(value: i32) -> (u32, u16) {
    let count = 32 - value.unsigned_abs().leading_zeros();
    let bits = if value < 0 { value - 1 } else { value };
    (count, (bits & ((1 << count) - 1)) as u16)
}

/// Give the symbols of a scan: sections F.1.2 and G.1.2.
fn symbols(
    parts: &[Part; 3],
    own: &[usize],
    (first, last): (usize, usize),
    ratio: usize,
    is_progressive: bool,
    mut give: impl FnMut(Symbol),
) {
    let mut before = [0i32; 3];
    let mut run = 0u32;
    let mut block = |waves: &Block, part: usize| {
        let table = usize::from(part > 0);
        if first == 0 {
            let value = i32::from(waves[0]);
            let (count, bits) = number(value - before[part]);
            before[part] = value;
            give((table, count as u8, count, bits));
        }
        if last == 0 {
            return;
        }
        let mut zeros = 0u8;
        for place in &ZIGZAG[first.max(1)..=last] {
            let value = waves[usize::from(*place)];
            if value == 0 {
                zeros += 1;
                continue;
            }
            end_run(&mut give, &mut run, 2 + table);
            while zeros >= 16 {
                give((2 + table, 0xf0, 0, 0));
                zeros -= 16;
            }
            let (count, bits) = number(value.into());
            give((2 + table, zeros << 4 | count as u8, count, bits));
            zeros = 0;
        }
        if zeros > 0 {
            run += 1;
            // Only the progressive process can say that many blocks end at once.
            if !is_progressive || run == 0x7fff {
                end_run(&mut give, &mut run, 2 + table);
            }
        }
    };
    if let [part] = own {
        let own = &parts[*part];
        for y in 0..own.blocks.1 {
            for waves in &own.waves[y * own.row..][..own.blocks.0] {
                block(waves, *part);
            }
        }
    } else {
        let units = parts[1].waves.len() / parts[1].row;
        for y in 0..units {
            for x in 0..parts[1].row {
                for down in 0..ratio {
                    for across in 0..ratio {
                        let place = (y * ratio + down) * parts[0].row + x * ratio + across;
                        block(&parts[0].waves[place], 0);
                    }
                }
                let place = y * parts[1].row + x;
                block(&parts[1].waves[place], 1);
                block(&parts[2].waves[place], 2);
            }
        }
    }
    end_run(&mut give, &mut run, 2 + usize::from(own[0] > 0));
}

/// Write one scan, with tables of its own codes. Its symbols are gone through twice, since a list
/// of them would take more memory than the picture.
fn scan(
    out: &mut Vec<u8>,
    parts: &[Part; 3],
    own: &[usize],
    (first, last): (usize, usize),
    ratio: usize,
    is_progressive: bool,
) -> Result<()> {
    let mut counts = [[0u32; 256]; 4];
    let count = |(table, symbol, ..): Symbol| {
        let own: &mut u32 = &mut counts[table][usize::from(symbol)];
        *own = own.saturating_add(1);
    };
    symbols(parts, own, (first, last), ratio, is_progressive, count);
    let codes = counts.map(|counts| {
        // No code of ones alone may be there, so one more symbol gets a place: section K.2.
        let mut all = [0; 257];
        all[..256].copy_from_slice(&counts);
        all[256] = 1;
        lengths(&all, 16)
    });
    let mut table = Vec::new();
    for (at, (lengths, counts)) in codes.iter().zip(&counts).enumerate() {
        if counts.iter().all(|count| *count == 0) {
            continue;
        }
        table.push(((at >> 1) << 4 | at & 1) as u8);
        let sorted = places(lengths);
        let mut counts = [0u8; 16];
        for symbol in &sorted {
            counts[usize::from(lengths[*symbol]) - 1] += 1;
        }
        // The symbol that is none has the last code, for it comes last among the rarest.
        if let Some(last) = counts.iter_mut().rev().find(|count| **count > 0) {
            *last -= 1;
        }
        table.extend(counts);
        table.extend(
            sorted
                .iter()
                .filter(|symbol| **symbol < 256)
                .map(|symbol| *symbol as u8),
        );
    }
    segment(out, 0xc4, &table)?;
    let mut head = vec![own.len() as u8];
    for part in own {
        let table = u8::from(*part > 0);
        head.extend([*part as u8 + 1, table << 4 | table]);
    }
    head.extend([first as u8, last as u8, 0]);
    segment(out, 0xda, &head)?;

    let codes: Vec<Vec<(u16, u8)>> = codes
        .iter()
        .map(|lengths| {
            let mut codes = vec![(0, 0); 257];
            let (mut code, mut length) = (0u32, 0);
            for symbol in places(lengths) {
                let own = lengths[symbol];
                code <<= own - length;
                length = own;
                codes[symbol] = (code as u16, own);
                code += 1;
            }
            codes
        })
        .collect();
    let (mut hold, mut held) = (0u64, 0u32);
    let stuffed = |out: &mut Vec<u8>, bytes: &[u8]| {
        for byte in bytes {
            out.push(*byte);
            if *byte == 0xff {
                out.push(0);
            }
        }
    };
    let put = |(table, symbol, count, bits): Symbol| {
        let (code, length) = codes[table][usize::from(symbol)];
        hold = (hold << length | u64::from(code)) << count | u64::from(bits);
        held += u32::from(length) + count;
        if held >= 32 {
            held -= 32;
            let word = (hold >> held) as u32;
            // Most words have no byte of ones, which would be a zero in the opposite of them.
            let zeros = !word;
            if zeros.wrapping_sub(0x0101_0101) & word & 0x8080_8080 == 0 {
                out.extend(word.to_be_bytes());
            } else {
                stuffed(out, &word.to_be_bytes());
            }
        }
    };
    symbols(parts, own, (first, last), ratio, is_progressive, put);
    // The last byte ends with ones.
    let word = (hold << 32 | 0xffff_ffff) >> held;
    stuffed(
        out,
        &(word as u32).to_be_bytes()[..held.div_ceil(8) as usize],
    );
    Ok(())
}

fn end_run(give: &mut impl FnMut(Symbol), run: &mut u32, table: usize) {
    if *run > 0 {
        let count = 31 - run.leading_zeros();
        let bits = *run - (1 << count);
        give((table, (count << 4) as u8, count, bits as u16));
        *run = 0;
    }
}
