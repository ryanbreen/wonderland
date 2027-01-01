//! PNG by the third edition of the W3C's specification, without what only a moving picture has.
use crate::{
    field, grow, palette::Table, Colors, Error, Picture, Pixel, Result, Rows, Shape, ENDS,
};
use bu_crc::crc32;
use bu_flate::{Format, Work};
use std::io::{self, Write};

const BROKEN: Error = Error("the picture is damaged");
/// Where the pixels of the seven passes begin, and how far they are from one another: section 8.1.
const PASSES: [(usize, usize, usize, usize); 7] = [
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
];

pub fn size(bytes: &[u8]) -> Option<(usize, usize)> {
    let head = bytes.get(16..24)?;
    let number = |at: usize| {
        head[at..at + 4]
            .iter()
            .fold(0, |sum, byte| sum << 8 | usize::from(*byte))
    };
    Some((number(0), number(4)))
}

/// What IHDR, PLTE, and tRNS say.
struct Head {
    width: usize,
    height: usize,
    depth: usize,
    /// How many samples a pixel has.
    samples: usize,
    is_palette: bool,
    is_interlaced: bool,
    palette: Vec<Pixel>,
    /// The color that is not there at all, as its samples are in the file.
    hole: Option<[u16; 3]>,
}
impl Head {
    fn read(body: &[u8]) -> Result<Self> {
        let body: &[u8; 13] = body.first_chunk().ok_or(ENDS)?;
        let number = |at: usize| {
            body[at..at + 4]
                .iter()
                .fold(0, |sum, byte| sum << 8 | usize::from(*byte))
        };
        let [depth, kind, packing, filter, interlace] = [8, 9, 10, 11, 12].map(|at| body[at]);
        let samples = match kind {
            0 | 3 => 1,
            2 => 3,
            4 => 2,
            6 => 4,
            _ => return Err(BROKEN),
        };
        let is_right = match (kind, depth) {
            (0, 1 | 2 | 4 | 8 | 16) | (3, 1 | 2 | 4 | 8) => true,
            (2 | 4 | 6, 8 | 16) => true,
            _ => false,
        };
        let (width, height) = (number(0), number(4));
        let is_small = width <= 0x7fff_ffff && height <= 0x7fff_ffff;
        if !is_right || !is_small || packing != 0 || filter != 0 || interlace > 1 {
            return Err(BROKEN);
        }
        Ok(Self {
            width,
            height,
            depth: depth.into(),
            samples,
            is_palette: kind == 3,
            is_interlaced: interlace == 1,
            palette: Vec::new(),
            hole: None,
        })
    }
    fn colors(&self) -> Colors {
        match (self.samples, self.depth) {
            // Grays fit into a palette, too.
            (1, _) => Colors::Palette,
            _ => Colors::Alpha,
        }
    }
    /// How many bytes a row of so many pixels has.
    fn row(&self, width: usize) -> usize {
        (width * self.samples * self.depth).div_ceil(8)
    }
    /// How many pixels a row of a pass has, and how many rows there are.
    fn pass(&self, (left, top, across, down): (usize, usize, usize, usize)) -> (usize, usize) {
        let wide = self.width.saturating_sub(left).div_ceil(across);
        match wide {
            0 => (0, 0),
            _ => (wide, self.height.saturating_sub(top).div_ceil(down)),
        }
    }
    /// How many bytes all rows have, without those that name their filters, and how many rows.
    fn bytes(&self) -> (u64, u64) {
        let whole = [(0, 0, 1, 1)];
        let passes = match self.is_interlaced {
            true => &PASSES[..],
            false => &whole,
        };
        passes.iter().fold((0u64, 0u64), |(bytes, rows), pass| {
            let (wide, high) = self.pass(*pass);
            let own = (self.row(wide) as u64).saturating_mul(high as u64);
            (bytes.saturating_add(own), rows + high as u64)
        })
    }
    /// Put the rows of the seven passes together.
    fn weave(&self, whole: &[u8], rows: &mut dyn Rows) -> Result<()> {
        let mut at = 0;
        let passes = PASSES.map(|pass| {
            let (wide, high) = self.pass(pass);
            let start = at;
            at += self.row(wide) * high;
            (start, wide)
        });
        let mut line = vec![[0; 4]; self.width];
        let mut part = line.clone();
        for y in 0..self.height {
            for ((left, top, across, down), (start, wide)) in PASSES.into_iter().zip(passes) {
                if wide == 0 || y < top || (y - top) % down != 0 {
                    continue;
                }
                let size = self.row(wide);
                let own = whole[start + (y - top) / down * size..].get(..size);
                self.paint(own.ok_or(ENDS)?, &mut part[..wide])?;
                for (to, own) in line[left..].iter_mut().step_by(across).zip(&part) {
                    *to = *own;
                }
            }
            rows.row(&line);
        }
        Ok(())
    }
    /// The pixels of a row.
    fn paint(&self, row: &[u8], out: &mut [Pixel]) -> Result<()> {
        match (self.samples, self.depth) {
            (1, depth @ (1 | 2 | 4 | 8)) => {
                let mask = 0xff >> (8 - depth);
                for (x, to) in out.iter_mut().enumerate() {
                    let bit = x * depth;
                    let value = row[bit / 8] >> (8 - depth - bit % 8) & mask;
                    *to = match self.is_palette {
                        true => *self.palette.get(usize::from(value)).ok_or(BROKEN)?,
                        false => {
                            let gray = value * (255 / mask);
                            let is_hole = self.hole.is_some_and(|hole| hole[0] == value.into());
                            [gray, gray, gray, if is_hole { 0 } else { 255 }]
                        }
                    };
                }
            }
            (3, 8) if self.hole.is_none() => {
                for (to, own) in out.iter_mut().zip(row.chunks_exact(3)) {
                    *to = [own[0], own[1], own[2], 255];
                }
            }
            (4, 8) => {
                for (to, own) in out.iter_mut().zip(row.chunks_exact(4)) {
                    *to = [own[0], own[1], own[2], own[3]];
                }
            }
            (samples, depth) => {
                // Of 16 bits, the upper eight are enough for the eyes, but not for the hole.
                let bytes = depth / 8;
                for (to, own) in out.iter_mut().zip(row.chunks_exact(samples * bytes)) {
                    let high = |at: usize| own[at * bytes];
                    *to = match samples {
                        1 => [high(0), high(0), high(0), 255],
                        2 => [high(0), high(0), high(0), high(1)],
                        3 => [high(0), high(1), high(2), 255],
                        _ => [high(0), high(1), high(2), high(3)],
                    };
                    if let Some(hole) = self.hole {
                        let whole = |at: usize| match bytes {
                            1 => u16::from(own[at]),
                            _ => u16::from(own[at * 2]) << 8 | u16::from(own[at * 2 + 1]),
                        };
                        if (0..samples.min(3)).all(|at| whole(at) == hole[at]) {
                            to[3] = 0;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// Take away the filter of a row: section 9.2. BEFORE is the row above it.
fn unfilter(kind: u8, row: &mut [u8], before: &[u8], step: usize) -> Result<()> {
    match kind {
        0 => (),
        1 => {
            for at in step..row.len() {
                row[at] = row[at].wrapping_add(row[at - step]);
            }
        }
        2 => {
            for (own, above) in row.iter_mut().zip(before) {
                *own = own.wrapping_add(*above);
            }
        }
        3 => {
            for at in 0..row.len() {
                let left = if at < step { 0 } else { row[at - step] };
                let mean = (u16::from(left) + u16::from(before[at])) >> 1;
                row[at] = row[at].wrapping_add(mean as u8);
            }
        }
        4 => match step {
            3 => unfilter_paeth::<3>(row, before),
            4 => unfilter_paeth::<4>(row, before),
            _ => {
                for at in 0..row.len() {
                    let (left, corner) = match at < step {
                        true => (0, 0),
                        false => (row[at - step], before[at - step]),
                    };
                    row[at] = row[at].wrapping_add(paeth(left, before[at], corner));
                }
            }
        },
        _ => return Err(BROKEN),
    }
    Ok(())
}
fn unfilter_paeth<const N: usize>(row: &mut [u8], before: &[u8]) {
    let (mut left, mut corner) = ([0u8; N], [0u8; N]);
    for (own, above) in row.chunks_exact_mut(N).zip(before.chunks_exact(N)) {
        for at in 0..N {
            left[at] = own[at].wrapping_add(paeth(left[at], above[at], corner[at]));
            (own[at], corner[at]) = (left[at], above[at]);
        }
    }
}
/// The neighbor that is nearest to left + above - corner: section 9.4.
#[inline(always)]
fn paeth(left: u8, above: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(above), i16::from(corner));
    let to_left = b.wrapping_sub(c).wrapping_abs();
    let to_above = a.wrapping_sub(c).wrapping_abs();
    let to_corner = a
        .wrapping_add(b)
        .wrapping_sub(c.wrapping_mul(2))
        .wrapping_abs();
    let near = if to_above <= to_corner { above } else { corner };
    if to_left <= to_above && to_left <= to_corner {
        left
    } else {
        near
    }
}

/// Takes the unpacked data, and gives the rows.
struct Painter<'a> {
    head: &'a Head,
    rows: &'a mut dyn Rows,
    /// The bytes of the rows that came, where these are those of seven passes.
    whole: Vec<u8>,
    pass: usize,
    /// How many pixels a row of this pass has, how many rows, and which one is next.
    size: (usize, usize),
    y: usize,
    /// The filter and the bytes of this row, how many are there, and the row above it.
    row: Vec<u8>,
    held: usize,
    before: Vec<u8>,
    line: Vec<Pixel>,
    is_done: bool,
    error: Option<Error>,
}
impl Painter<'_> {
    /// Go to the next pass that has any pixels.
    fn begin(&mut self) {
        loop {
            self.size = match (self.head.is_interlaced, self.pass) {
                (true, 7..) | (false, 1..) => {
                    self.is_done = true;
                    return;
                }
                (false, _) => (self.head.width, self.head.height),
                (true, pass) => self.head.pass(PASSES[pass]),
            };
            if self.size.0 > 0 && self.size.1 > 0 {
                break;
            }
            self.pass += 1;
        }
        let count = self.head.row(self.size.0);
        self.row.resize(count + 1, 0);
        self.before.clear();
        self.before.resize(count, 0);
        (self.y, self.held) = (0, 0);
    }
    fn paint(&mut self) -> Result<()> {
        let step = (self.head.samples * self.head.depth / 8).max(1);
        let kind = self.row[0];
        unfilter(kind, &mut self.row[1..], &self.before, step)?;
        if self.head.is_interlaced {
            let whole = self.head.bytes().0 as usize;
            grow(&mut self.whole, self.row.len() - 1, whole);
            self.whole.extend_from_slice(&self.row[1..]);
        } else {
            self.head.paint(&self.row[1..], &mut self.line)?;
            self.rows.row(&self.line);
        }
        self.before.copy_from_slice(&self.row[1..]);
        self.held = 0;
        self.y += 1;
        if self.y == self.size.1 {
            self.pass += 1;
            self.begin();
        }
        Ok(())
    }
}
impl Write for Painter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut rest = bytes;
        while !rest.is_empty() && !self.is_done {
            let count = rest.len().min(self.row.len() - self.held);
            self.row[self.held..self.held + count].copy_from_slice(&rest[..count]);
            self.held += count;
            rest = &rest[count..];
            if self.held == self.row.len() {
                if let Err(error) = self.paint() {
                    self.error = Some(error);
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
        }
        if self.is_done {
            // More data than the picture has pixels are not read.
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn read(bytes: &[u8], most: u64, rows: &mut dyn Rows) -> Result<()> {
    let mut at = 8;
    let mut head: Option<Head> = None;
    let mut data: Vec<u8> = Vec::new();
    while let Some(start) = bytes.get(at..at + 8) {
        let length = start[..4]
            .iter()
            .fold(0, |sum, byte| sum << 8 | usize::from(*byte));
        let name = &start[4..];
        let end = at + 8 + length;
        let body = bytes.get(at + 8..end).ok_or(ENDS)?;
        let sum = bytes.get(end..end + 4).ok_or(ENDS)?;
        if head.is_none() != (name == b"IHDR") {
            return Err(BROKEN);
        }
        if crc32(0, &bytes[at + 4..end]).to_be_bytes() != sum {
            // A chunk that no reader needs may be as it wants.
            if name[0] & 0x20 == 0 {
                return Err(BROKEN);
            }
            at = end + 4;
            continue;
        }
        at = end + 4;
        match (name, &mut head) {
            (b"IHDR", head) => *head = Some(Head::read(body)?),
            (b"PLTE", Some(head)) => {
                let colors = body.chunks_exact(3).take(256);
                head.palette = colors.map(|own| [own[0], own[1], own[2], 255]).collect();
            }
            (b"tRNS", Some(head)) => {
                if head.is_palette {
                    for (color, alpha) in head.palette.iter_mut().zip(body) {
                        color[3] = *alpha;
                    }
                } else if head.samples == 1 || head.samples == 3 {
                    let mut hole = [0; 3];
                    for (hole, own) in hole.iter_mut().zip(body.chunks_exact(2)) {
                        *hole = u16::from(own[0]) << 8 | u16::from(own[1]);
                    }
                    if body.len() < 2 * head.samples {
                        continue;
                    }
                    head.hole = Some(hole);
                }
            }
            (b"IDAT", _) => {
                if data.is_empty() {
                    data.reserve_exact(bytes.len());
                }
                data.extend_from_slice(body);
            }
            (b"IEND", _) => break,
            // Nobody can show a picture without a chunk that is needed and that nobody knows.
            _ if name[0] & 0x20 == 0 => return Err(BROKEN),
            _ => (),
        }
    }
    let head = head.ok_or(ENDS)?;
    let shape = Shape {
        width: head.width,
        height: head.height,
        colors: head.colors(),
    };
    let shape = shape.check(most)?;
    // One byte of packed data gives 1032 at most: section 3.2.5 of RFC 1951.
    let (size, count) = head.bytes();
    let size = size.saturating_add(count);
    if size / 1032 > data.len() as u64 {
        return Err(ENDS);
    }
    rows.start(shape, 1)?;
    let mut painter = Painter {
        head: &head,
        rows,
        whole: Vec::new(),
        pass: 0,
        size: (0, 0),
        y: 0,
        row: Vec::new(),
        held: 0,
        before: Vec::new(),
        line: match head.is_interlaced {
            true => Vec::new(),
            false => vec![[0; 4]; head.width],
        },
        is_done: false,
        error: None,
    };
    painter.begin();
    // Each step of the work gives a byte, and blocks that give none are what the limit is for.
    let steps = size
        .saturating_add(8 * head.height as u64)
        .saturating_mul(4);
    let steps = steps.saturating_add(data.len() as u64 * 8 + 4096);
    let mut work = Work::limited(steps);
    let done = bu_flate::decode(&mut &data[..], &mut painter, Format::Zlib, &mut work);
    if !painter.is_done {
        return Err(painter.error.unwrap_or(match done {
            Err(error) if error.kind() != io::ErrorKind::UnexpectedEof => BROKEN,
            _ => ENDS,
        }));
    }
    if head.is_interlaced {
        let whole = std::mem::take(&mut painter.whole);
        return head.weave(&whole, rows);
    }
    Ok(())
}
/// How much memory it takes to read a picture.
pub fn need(bytes: &[u8]) -> u64 {
    let head = bytes.get(16..).and_then(|body| Head::read(body).ok());
    head.map_or(0, |head| {
        let rows = match head.is_interlaced {
            true => head.bytes().0,
            false => 2 * head.row(head.width) as u64,
        };
        // Two rows of pixels at most, and the packed data.
        rows.saturating_add(8 * head.width as u64)
            .saturating_add(bytes.len() as u64)
    })
}

/// Write a picture, with its palette if it has one.
pub fn write(picture: &Picture, table: Option<&Table>, is_interlaced: bool) -> Result<Vec<u8>> {
    let (width, height) = (picture.width, picture.height);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut head = Vec::new();
    head.extend(field(width, 31)?.to_be_bytes());
    head.extend(field(height, 31)?.to_be_bytes());
    // Few colors need few bits.
    let depth = match table.map_or(256, |table| table.colors.len()) {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    };
    let has_alpha = picture.pixels.iter().any(|pixel| pixel[3] != 255);
    let (kind, samples) = match (table, has_alpha) {
        (Some(_), _) => (3, 1),
        (_, true) => (6, 4),
        _ => (2, 3),
    };
    head.extend([depth, kind, 0, 0, u8::from(is_interlaced)]);
    chunk(&mut out, b"IHDR", &head)?;
    if let Some(table) = table {
        let colors: Vec<u8> = table
            .colors
            .iter()
            .flat_map(|color| [color[0], color[1], color[2]])
            .collect();
        chunk(&mut out, b"PLTE", &colors)?;
        // The transparent ones are the first ones.
        let holes = table.colors.iter().take_while(|color| color[3] != 255);
        let holes: Vec<u8> = holes.map(|color| color[3]).collect();
        if !holes.is_empty() {
            chunk(&mut out, b"tRNS", &holes)?;
        }
    }
    let whole = [(0, 0, 1, 1)];
    let passes = if is_interlaced { &PASSES[..] } else { &whole };
    let bits = samples * usize::from(depth);
    let sizes = passes.iter().map(|(left, top, across, down)| {
        let wide = width.saturating_sub(*left).div_ceil(*across);
        height.saturating_sub(*top).div_ceil(*down) * (1 + (wide * bits).div_ceil(8))
    });
    let mut data = Vec::with_capacity(sizes.sum());
    let mut line = Vec::new();
    for (left, top, across, down) in passes.iter().copied() {
        let mut before = Vec::new();
        let count = width.saturating_sub(left).div_ceil(across);
        if count == 0 {
            continue;
        }
        for y in (top..height).step_by(down) {
            line.clear();
            let places = (left..width).step_by(across).map(|x| y * width + x);
            match table {
                Some(table) => {
                    let mut byte = 0;
                    for (x, place) in places.enumerate() {
                        let bit = x * usize::from(depth) % 8;
                        byte |= table.places[place] << (8 - usize::from(depth) - bit);
                        if bit + usize::from(depth) == 8 || x + 1 == count {
                            line.push(byte);
                            byte = 0;
                        }
                    }
                    // What stands for a color has no neighbors that are like it.
                    data.push(0);
                    data.extend_from_slice(&line);
                }
                None => {
                    for place in places {
                        line.extend_from_slice(&picture.pixels[place][..samples]);
                    }
                    before.resize(line.len(), 0);
                    filter(&line, &before, samples, &mut data);
                    std::mem::swap(&mut line, &mut before);
                }
            }
        }
    }
    // Whatever does not get smaller takes a few bytes more.
    out.reserve_exact(data.len() + data.len() / 1000 + 256);
    let start = out.len();
    out.extend(b"\0\0\0\0IDAT");
    // Writing into memory does not fail.
    let _ = bu_flate::encode(&mut &data[..], &mut out, Format::Zlib, 6, None, 0);
    drop(data);
    seal(&mut out, start)?;
    chunk(&mut out, b"IEND", &[])?;
    Ok(out)
}

fn chunk(out: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) -> Result<()> {
    let start = out.len();
    out.extend([0; 4]);
    out.extend(name);
    out.extend(body);
    seal(out, start)
}
/// Give the chunk that begins at START and ends here its length and its sum.
fn seal(out: &mut Vec<u8>, start: usize) -> Result<()> {
    let length = field(out.len() - start - 8, 31)?.to_be_bytes();
    out[start..start + 4].copy_from_slice(&length);
    let sum = crc32(0, &out[start + 4..]);
    out.extend(sum.to_be_bytes());
    Ok(())
}

/// Put a row behind the others with the filter that leaves the least: section 12.7.
fn filter(row: &[u8], before: &[u8], step: usize, out: &mut Vec<u8>) {
    let start = out.len();
    let end = start + 1 + row.len();
    let weight = |bytes: &[u8]| {
        let sizes = bytes
            .iter()
            .map(|byte| u64::from((*byte as i8).unsigned_abs()));
        sizes.fold(0u64, |sum, size| sum.wrapping_add(size))
    };
    out.push(0);
    out.extend_from_slice(row);
    let mut best = weight(row);
    let mut own = vec![0; row.len()];
    for kind in [1u8, 2, 3, 4] {
        match kind {
            1 => {
                own[..step].copy_from_slice(&row[..step]);
                for ((to, own), left) in own[step..].iter_mut().zip(&row[step..]).zip(row) {
                    *to = own.wrapping_sub(*left);
                }
            }
            2 => {
                for ((to, own), above) in own.iter_mut().zip(row).zip(before) {
                    *to = own.wrapping_sub(*above);
                }
            }
            3 => {
                for at in 0..step {
                    own[at] = row[at].wrapping_sub(before[at] >> 1);
                }
                let parts = row[step..].iter().zip(row).zip(&before[step..]);
                for (to, ((own, left), above)) in own[step..].iter_mut().zip(parts) {
                    let mean = (u16::from(*left) + u16::from(*above)) >> 1;
                    *to = own.wrapping_sub(mean as u8);
                }
            }
            _ => {
                for at in 0..step {
                    own[at] = row[at].wrapping_sub(before[at]);
                }
                let parts = row[step..]
                    .iter()
                    .zip(row)
                    .zip(before[step..].iter().zip(before));
                for (to, ((own, left), (above, corner))) in own[step..].iter_mut().zip(parts) {
                    *to = own.wrapping_sub(paeth(*left, *above, *corner));
                }
            }
        }
        let own_weight = weight(&own);
        if own_weight < best {
            best = own_weight;
            out[start] = kind;
            out[start + 1..end].copy_from_slice(&own);
        }
    }
}
