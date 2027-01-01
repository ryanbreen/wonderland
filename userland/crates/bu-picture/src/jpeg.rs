//! JPEG by ITU-T T.81: the baseline, extended, and progressive processes with Huffman codes and
//! eight bits for a sample. The colors are those of JFIF (T.871), and Adobe's marker APP14 says
//! which others a file has.
mod scan;
mod wave;
mod write;
use crate::{grow, two, two_little, Colors, Error, Pixel, Result, Rows, Shape, ENDS};
use scan::{Bits, Table};
use wave::Waves;
pub use write::write;

/// Where each coefficient of the zigzag order stands in a block: Figure A.6.
pub const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];
/// How often all blocks of a picture may be gone through. Progressive files do so about ten
/// times, and one that does so thousands of times only takes time.
const PASSES: u64 = 200;

type Block = [i16; 64];
const NOTHING: Block = [0; 64];

/// One of the planes of samples.
struct Part {
    id: u8,
    /// How many blocks a unit of all planes has of this one, across and down.
    across: usize,
    down: usize,
    quantizer: usize,
    /// How many blocks have something to show, and how many there are with those that only fill
    /// the last units.
    blocks: (usize, usize),
    room: (usize, usize),
    /// How many samples come out of a block, across and down.
    side: (usize, usize),
    /// How many rows of blocks there is room for.
    high: usize,
    samples: Vec<u8>,
    /// The coefficients, where they come in more than one scan.
    waves: Vec<Block>,
    /// The size of the steps as they were when the first scan of this plane began.
    steps: Option<Box<[f32; 64]>>,
}
impl Part {
    fn stride(&self) -> usize {
        self.room.0 * self.side.0
    }
    /// Have room for so many rows of blocks. A gray that has nothing on it stands for what a file
    /// that ends early does not have.
    fn settle(&mut self, high: usize) {
        let row = self.stride() * self.side.1;
        let more = high * row - self.samples.len();
        grow(&mut self.samples, more, self.room.1 * row);
        self.samples.resize(high * row, 128);
        self.high = high;
    }
    /// The same for the coefficients.
    fn settle_waves(&mut self, high: usize) {
        let (row, whole) = (self.room.0, self.room.0 * self.room.1);
        if self.waves.len() < high * row {
            let more = high * row - self.waves.len();
            grow(&mut self.waves, more, whole);
            self.waves.resize(high * row, NOTHING);
        }
    }
}
struct Frame {
    width: usize,
    height: usize,
    is_progressive: bool,
    parts: Vec<Part>,
    /// The most blocks of a plane in a unit, across and down, and the units of the picture.
    most: (usize, usize),
    units: (usize, usize),
}
impl Frame {
    /// Read SOF: section B.2.2.
    fn read(body: &[u8], is_progressive: bool) -> Result<Self> {
        const BAD: Error = Error("the picture has no usable frame");
        let count = usize::from(*body.get(5).ok_or(ENDS)?);
        if body[0] != 8 {
            return Err(Error("the samples have other than eight bits"));
        }
        let (height, width) = (two(body, 1).ok_or(ENDS)?, two(body, 3).ok_or(ENDS)?);
        if !matches!(count, 1 | 3 | 4) || body.len() < 6 + 3 * count || width == 0 || height == 0 {
            return Err(BAD);
        }
        let mut parts = Vec::with_capacity(count);
        for own in body[6..6 + 3 * count].chunks_exact(3) {
            let (across, down) = (usize::from(own[1] >> 4), usize::from(own[1] & 15));
            if !(1..=4).contains(&across) || !(1..=4).contains(&down) || own[2] > 3 {
                return Err(BAD);
            }
            // The planes of one picture alone have no others to be finer than.
            let (across, down) = if count == 1 { (1, 1) } else { (across, down) };
            parts.push(Part {
                id: own[0],
                across,
                down,
                quantizer: usize::from(own[2]),
                blocks: (0, 0),
                room: (0, 0),
                side: (8, 8),
                high: 0,
                samples: Vec::new(),
                waves: Vec::new(),
                steps: None,
            });
        }
        let most = parts.iter().fold((1, 1), |(across, down), part| {
            (part.across.max(across), part.down.max(down))
        });
        // Samples that fall between those of another plane are in the text, but in no files.
        if parts
            .iter()
            .any(|part| most.0 % part.across != 0 || most.1 % part.down != 0)
        {
            return Err(BAD);
        }
        let units = (width.div_ceil(8 * most.0), height.div_ceil(8 * most.1));
        for part in &mut parts {
            let own =
                |size: usize, own: usize, most: usize| (size * own).div_ceil(most).div_ceil(8);
            part.blocks = (
                own(width, part.across, most.0),
                own(height, part.down, most.1),
            );
            part.room = (units.0 * part.across, units.1 * part.down);
        }
        Ok(Self {
            width,
            height,
            is_progressive,
            parts,
            most,
            units,
        })
    }
    /// How many blocks have something to show.
    fn blocks(&self) -> u64 {
        let own = |part: &Part| part.blocks.0 as u64 * part.blocks.1 as u64;
        self.parts.iter().map(own).sum()
    }
    /// Say how many samples a block has.
    fn settle(&mut self, reduction: usize) {
        let side = 8 / reduction;
        for part in &mut self.parts {
            // A plane with fewer samples keeps more of each block, so that it has as many as the
            // others where that goes.
            let own = |most: usize, own: usize| match most / own {
                ratio if ratio.is_power_of_two() => (side * ratio).min(8),
                _ => side,
            };
            part.side = (own(self.most.0, part.across), own(self.most.1, part.down));
        }
    }
}

/// The segments of a file, one after the other: the marker, and what is in the segment.
struct Segments<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl<'a> Segments<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 2 }
    }
    /// Nothing means that the file ends, whether it says so or not.
    fn next(&mut self) -> Option<(u8, &'a [u8])> {
        loop {
            // Something else than a marker is no reason to give up.
            let skip = self
                .bytes
                .get(self.at..)?
                .iter()
                .position(|byte| *byte == 0xff)?;
            self.at += skip + 1;
            let marker = *self.bytes.get(self.at)?;
            match marker {
                0xff => continue,
                0 | 1 | 0xd0..=0xd8 => self.at += 1,
                0xd9 => return None,
                _ => {
                    self.at += 1;
                    let length = two(self.bytes, self.at)?.max(2);
                    let end = (self.at + length).min(self.bytes.len());
                    let body = self.bytes.get(self.at + 2..end)?;
                    self.at = end;
                    return Some((marker, body));
                }
            }
        }
    }
}

pub fn size(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut segments = Segments::new(bytes);
    while let Some((marker, body)) = segments.next() {
        // All of these begin a frame, also those of the processes that are not here.
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            return Some((two(body, 3)?, two(body, 1)?));
        }
    }
    None
}

/// How much memory it takes to read a picture.
pub fn need(bytes: &[u8]) -> u64 {
    let mut segments = Segments::new(bytes);
    while let Some((marker, body)) = segments.next() {
        if matches!(marker, 0xc0..=0xc2) {
            let frame = Frame::read(body, marker == 0xc2);
            return frame.map_or(0, |frame| {
                let blocks = |part: &Part| part.room.0 as u64 * part.room.1 as u64;
                // The samples, the coefficients, and where the parts between restarts end.
                let waves = if frame.is_progressive { 128 } else { 0 };
                let each = 64 + waves + 16;
                let all = frame.parts.iter().map(blocks).sum::<u64>() * each;
                all + 8 * frame.width as u64 + bytes.len() as u64
            });
        }
    }
    0
}

/// How the picture has to be turned to stand upright, from 1 to 8, as the first directory of Exif
/// says (CIPA DC-008, sections 4.5.2, 4.6.2, and 4.6.4). 1 is a picture that stands upright. A
/// file has one segment of Exif, so that no other one counts.
pub fn orientation(bytes: &[u8]) -> u8 {
    let mut segments = Segments::new(bytes);
    while let Some((marker, body)) = segments.next() {
        match marker {
            0xe1 => {
                if let Some(own) = body.strip_prefix(b"Exif\0\0") {
                    return exif(own).unwrap_or(1);
                }
            }
            0xda => break,
            _ => (),
        }
    }
    1
}
fn exif(body: &[u8]) -> Option<u8> {
    let is_little = match body.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let two = |at: usize| match is_little {
        true => two_little(body, at),
        false => two(body, at),
    };
    let start = match is_little {
        true => two(4)? | two(6)? << 16,
        false => two(4)? << 16 | two(6)?,
    };
    // No more entries than there are bytes for.
    let count = two(start)?.min((body.len() - start - 2) / 12);
    let entry = (0..count)
        .map(|at| start + 2 + 12 * at)
        .find(|at| two(*at) == Some(0x112))?;
    // One number of the type SHORT.
    let value = two(entry + 8).filter(|_| two(entry + 2) == Some(3))?;
    u8::try_from(value).ok().filter(|own| (1..=8).contains(own))
}

/// What the marker of Adobe says of the colors.
#[derive(Clone, Copy, PartialEq)]
enum Adobe {
    Absent,
    Plain,
    Ycc,
}

struct Reader {
    steps: [Option<Box<[f32; 64]>>; 4],
    dc: [Option<Table>; 4],
    ac: [Option<Table>; 4],
    restart: usize,
    frame: Option<Frame>,
    adobe: Adobe,
    is_jfif: bool,
    waves: Waves,
    /// How many blocks may be gone through yet.
    left: u64,
}

pub fn read(bytes: &[u8], most: u64, rows: &mut dyn Rows) -> Result<()> {
    let mut reader = Reader {
        steps: Default::default(),
        dc: Default::default(),
        ac: Default::default(),
        restart: 0,
        frame: None,
        adobe: Adobe::Absent,
        is_jfif: false,
        waves: Waves::new(),
        left: 0,
    };
    let mut segments = Segments::new(bytes);
    let mut has_scan = false;
    while let Some((marker, body)) = segments.next() {
        match marker {
            0xdb => reader.quantizers(body)?,
            0xc4 => reader.tables(body)?,
            0xdd => reader.restart = two(body, 0).ok_or(ENDS)?,
            0xe0 => reader.is_jfif |= body.starts_with(b"JFIF\0"),
            0xee if body.starts_with(b"Adobe") && body.len() >= 12 => {
                reader.adobe = if body[11] == 0 {
                    Adobe::Plain
                } else {
                    Adobe::Ycc
                };
            }
            0xc0..=0xc2 => {
                if reader.frame.is_some() {
                    return Err(Error("the picture has two frames"));
                }
                let mut frame = Frame::read(body, marker == 0xc2)?;
                let shape = Shape {
                    width: frame.width,
                    height: frame.height,
                    colors: Colors::Full,
                };
                let shape = shape.check(most)?;
                // Each block takes one bit at least.
                if frame.blocks() / 8 > (bytes.len() - segments.at) as u64 {
                    return Err(ENDS);
                }
                let reduction = rows.start(shape, 8)?;
                frame.settle(reduction);
                let blocks = |part: &Part| (part.room.0 * part.room.1) as u64;
                reader.left = PASSES * frame.parts.iter().map(blocks).sum::<u64>();
                reader.waves.reduce(reduction);
                reader.frame = Some(frame);
            }
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Err(Error("the picture is coded in a way that is not read"));
            }
            0xda => {
                // No part between two restarts is without a block.
                let blocks = |part: &Part| part.room.0 * part.room.1;
                let most = reader.frame.as_ref();
                let most = most.map_or(0, |frame| frame.parts.iter().map(blocks).sum());
                let (data, ends, after) = scan::split(&bytes[segments.at..], most);
                segments.at += after;
                match reader.scan(body, &data, &ends) {
                    Ok(()) => has_scan = true,
                    // What came before it can be shown.
                    Err(_) if has_scan => break,
                    Err(error) => return Err(error),
                }
                if reader.left == 0 {
                    break;
                }
            }
            _ => (),
        }
    }
    if !has_scan {
        return Err(ENDS);
    }
    reader.finish(rows)
}

impl Reader {
    /// Read DQT: section B.2.4.1.
    fn quantizers(&mut self, mut body: &[u8]) -> Result<()> {
        while let [first, rest @ ..] = body {
            let is_wide = first >> 4 != 0;
            let size = if is_wide { 128 } else { 64 };
            let table = usize::from(first & 15);
            if table > 3 || rest.len() < size {
                return Err(ENDS);
            }
            let mut steps = Box::new([0.0; 64]);
            for (at, place) in ZIGZAG.iter().enumerate() {
                let step = if is_wide {
                    two(rest, 2 * at).ok_or(ENDS)?
                } else {
                    usize::from(rest[at])
                };
                steps[usize::from(*place)] = step as f32;
            }
            self.steps[table] = Some(steps);
            body = &rest[size..];
        }
        Ok(())
    }
    /// Read DHT: section B.2.4.2.
    fn tables(&mut self, mut body: &[u8]) -> Result<()> {
        while let [first, rest @ ..] = body {
            let counts: &[u8; 16] = rest.first_chunk().ok_or(ENDS)?;
            let count = counts
                .iter()
                .map(|count| usize::from(*count))
                .sum::<usize>();
            let symbols = rest.get(16..16 + count).ok_or(ENDS)?;
            let table = Table::new(counts, symbols).ok_or(Error("a table of codes is wrong"))?;
            let own = match first >> 4 {
                0 => &mut self.dc,
                _ => &mut self.ac,
            };
            *own.get_mut(usize::from(first & 15)).ok_or(ENDS)? = Some(table);
            body = &rest[16 + count..];
        }
        Ok(())
    }

    /// Read a scan: sections B.2.3, F.2.2, and G.2.
    fn scan(&mut self, head: &[u8], data: &[u8], ends: &[usize]) -> Result<()> {
        const BAD: Error = Error("the head of a scan is wrong");
        let frame = self.frame.as_mut().ok_or(BAD)?;
        let count = usize::from(*head.first().ok_or(ENDS)?);
        if !(1..=4).contains(&count) || head.len() < 4 + 2 * count {
            return Err(BAD);
        }
        let mut own: Vec<(usize, usize, usize)> = Vec::with_capacity(count);
        for pair in head[1..1 + 2 * count].chunks_exact(2) {
            let part = frame.parts.iter().position(|part| part.id == pair[0]);
            let part = part.ok_or(BAD)?;
            let (dc, ac) = (usize::from(pair[1] >> 4), usize::from(pair[1] & 15));
            if own.iter().any(|(other, ..)| *other == part) || dc > 3 || ac > 3 {
                return Err(BAD);
            }
            own.push((part, dc, ac));
        }
        let [first, last, bits] = *head[1 + 2 * count..].first_chunk().ok_or(ENDS)?;
        let (first, last) = (usize::from(first), usize::from(last));
        let (high, low) = (bits >> 4, bits & 15);
        let is_dc = first == 0;
        if frame.is_progressive {
            let is_right = last <= 63 && first <= last && low <= 13;
            if !is_right || is_dc && last != 0 || !is_dc && count != 1 {
                return Err(BAD);
            }
        }
        let missing = Error("a scan has no table of codes");
        for (part, dc, ac) in &own {
            let has = |is_asked: bool, table: &Option<Table>| !is_asked || table.is_some();
            let (needs_dc, needs_ac) = match frame.is_progressive {
                true => (is_dc && high == 0, !is_dc),
                false => (true, true),
            };
            if !has(needs_dc, &self.dc[*dc]) || !has(needs_ac, &self.ac[*ac]) {
                return Err(missing);
            }
            let part = &mut frame.parts[*part];
            if part.steps.is_none() {
                part.steps.clone_from(&self.steps[part.quantizer]);
            }
            if part.steps.is_none() {
                return Err(Error("a plane has no quantizer"));
            }
        }
        // One plane alone comes block by block, and without those that only fill a unit.
        let units = match own[..] {
            [(part, ..)] => frame.parts[part].blocks,
            _ => frame.units,
        };
        let is_alone = count == 1;
        let total = units.0 * units.1;
        let step = match self.restart {
            0 => total,
            step => step,
        };
        let is_progressive = frame.is_progressive;
        let mut starts = std::iter::once(0).chain(ends.iter().copied());
        for (at, begin) in (0..total).step_by(step).zip(&mut starts) {
            let end = ends.get(at / step).copied().unwrap_or(data.len());
            let mut bits = Bits::new(&data[begin..end]);
            let mut before = [0i32; 4];
            // How many blocks have nothing more in this band.
            let mut run = 0u32;
            for unit in at..(at + step).min(total) {
                let (x, y) = (unit % units.0, unit / units.0);
                for (index, (part, dc, ac)) in own.iter().enumerate() {
                    let part = &mut frame.parts[*part];
                    let (across, down) = match is_alone {
                        true => (1, 1),
                        false => (part.across, part.down),
                    };
                    self.left = self.left.saturating_sub((across * down) as u64);
                    let settled = (y + 1) * down;
                    if is_progressive {
                        part.settle_waves(settled);
                    } else if part.high < settled {
                        part.settle(settled);
                    }
                    for block in 0..across * down {
                        let place = (x * across + block % across, y * down + block / across);
                        let before = &mut before[index];
                        if is_progressive {
                            let own = &mut part.waves[place.1 * part.room.0 + place.0];
                            match (is_dc, high) {
                                (true, 0) => {
                                    let table = self.dc[*dc].as_ref().ok_or(missing)?;
                                    let value = before.wrapping_add(bits.difference(table));
                                    *before = value;
                                    own[0] = value.wrapping_shl(low.into()) as i16;
                                }
                                (true, _) => own[0] |= (bits.take(1) as i16) << low,
                                (false, 0) => {
                                    let table = self.ac[*ac].as_ref().ok_or(missing)?;
                                    bits.first_band(table, own, (first, last), low, &mut run);
                                }
                                _ => {
                                    let table = self.ac[*ac].as_ref().ok_or(missing)?;
                                    bits.next_band(table, own, (first, last), low, &mut run);
                                }
                            }
                        } else {
                            let tables = self.dc[*dc].as_ref().zip(self.ac[*ac].as_ref());
                            let (dc, ac) = tables.ok_or(missing)?;
                            let mut own = NOTHING;
                            let rows = bits.block(dc, ac, before, &mut own);
                            // The rest of a file that ends early stays gray.
                            if !bits.is_over() {
                                self.waves.show(&own, rows, part, place);
                            }
                        }
                    }
                }
                if bits.is_over() || self.left == 0 {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Give the rows, now that all planes are there.
    fn finish(mut self, rows: &mut dyn Rows) -> Result<()> {
        let mut frame = self.frame.take().ok_or(ENDS)?;
        if frame.is_progressive {
            for part in &mut frame.parts {
                let waves = std::mem::take(&mut part.waves);
                if part.steps.is_none() {
                    continue;
                }
                for (at, own) in waves.iter().enumerate() {
                    let place = (at % part.room.0, at / part.room.0);
                    if part.high <= place.1 {
                        part.settle(place.1 + 1);
                    }
                    // The last row that has anything.
                    let used = own.chunks_exact(8).rposition(|row| *row != [0; 8]);
                    self.waves
                        .show(own, used.map_or(1, |row| row + 1), part, place);
                }
            }
        }
        let reduction = self.waves.reduction;
        let width = frame.width.div_ceil(reduction);
        let height = frame.height.div_ceil(reduction);
        let ids = |ids: &[u8]| {
            frame
                .parts
                .iter()
                .map(|part| part.id)
                .eq(ids.iter().copied())
        };
        let is_ycc = match (frame.parts.len(), self.adobe) {
            (3, Adobe::Plain) => false,
            (3, Adobe::Absent) => self.is_jfif || !ids(b"RGB"),
            (_, adobe) => adobe == Adobe::Ycc,
        };
        // Programs of Adobe write how much of each ink is missing, and so do all others since.
        let mut lines = vec![vec![0u8; width]; frame.parts.len()];
        let mut line = vec![[0, 0, 0, 255]; width];
        let widest = frame.parts.iter().map(Part::stride).max();
        let gray = vec![128; widest.unwrap_or(0)];
        for y in 0..height {
            for (part, line) in frame.parts.iter().zip(&mut lines) {
                let side = 8 / reduction;
                let ratio =
                    |most: usize, own: usize, size: usize| (side * most / own / size).max(1);
                let across = ratio(frame.most.0, part.across, part.side.0);
                let down = ratio(frame.most.1, part.down, part.side.1);
                stretch(part, y, (across, down), &gray, line);
            }
            match &lines[..] {
                [one] => {
                    for (to, one) in line.iter_mut().zip(one) {
                        *to = [*one, *one, *one, 255];
                    }
                }
                [one, two, three] => paint(&mut line, one, two, three, is_ycc),
                [one, two, three, black] => {
                    paint(&mut line, one, two, three, is_ycc);
                    for (to, black) in line.iter_mut().zip(black) {
                        let black = u32::from(*black);
                        for own in &mut to[..3] {
                            // The three inks of YCCK come out as their opposites already.
                            let ink = u32::from(if is_ycc { 255 - *own } else { *own });
                            *own = ((ink * black + 127) / 255) as u8;
                        }
                    }
                }
                _ => return Err(ENDS),
            }
            rows.row(&line);
        }
        Ok(())
    }
}

/// Turn the samples of a row into colors: T.871 section 7.
fn paint(line: &mut [Pixel], one: &[u8], two: &[u8], three: &[u8], is_ycc: bool) {
    let parts = one.iter().zip(two).zip(three);
    if !is_ycc {
        for (to, ((one, two), three)) in line.iter_mut().zip(parts) {
            *to = [*one, *two, *three, 255];
        }
        return;
    }
    for (to, ((y, blue), red)) in line.iter_mut().zip(parts) {
        // The numbers have 14 bits behind the point. None of the sums leaves 32 bits.
        let y = (i32::from(*y) << 14) | 8192;
        let (blue, red) = (
            i32::from(*blue).wrapping_sub(128),
            i32::from(*red).wrapping_sub(128),
        );
        let clamp = |value: i32| (value >> 14).clamp(0, 255) as u8;
        *to = [
            clamp(y.wrapping_add(red.wrapping_mul(22970))),
            clamp(
                y.wrapping_sub(blue.wrapping_mul(5638))
                    .wrapping_sub(red.wrapping_mul(11700)),
            ),
            clamp(y.wrapping_add(blue.wrapping_mul(29032))),
            255,
        ];
    }
}

/// A row of a plane, as wide as the picture. Where the plane has half the samples, those in
/// between are a mean of their neighbors, of which the nearer one counts three times.
fn stretch(part: &Part, y: usize, (across, down): (usize, usize), gray: &[u8], line: &mut [u8]) {
    let stride = part.stride();
    let row = |at: usize| {
        let own = part.samples.get(at * stride..(at + 1) * stride);
        own.unwrap_or(&gray[..stride])
    };
    let at = y / down;
    if (across, down) == (1, 1) {
        line.copy_from_slice(&row(at)[..line.len()]);
        return;
    }
    if across > 2 || down > 2 {
        let row = row(at);
        for (x, to) in line.iter_mut().enumerate() {
            *to = row[x / across];
        }
        return;
    }
    let last = (part.blocks.1 * part.side.1).max(1) - 1;
    let near = match (down, y % 2) {
        (2, 0) => at.saturating_sub(1),
        (2, _) => (at + 1).min(last),
        _ => at,
    };
    let (own, near) = (row(at), row(near));
    if across == 1 {
        for ((to, own), near) in line.iter_mut().zip(own).zip(near) {
            *to = ((3 * u16::from(*own) + u16::from(*near) + 2) >> 2) as u8;
        }
        return;
    }
    let count = line.len().div_ceil(2);
    let sum = |at: usize| 3 * u16::from(own[at]) + u16::from(near[at]);
    let mut before = sum(0);
    let mut this = before;
    for (x, pair) in line.chunks_mut(2).enumerate() {
        let after = if x + 1 < count { sum(x + 1) } else { this };
        pair[0] = ((3 * this + before + 8) >> 4) as u8;
        if let Some(to) = pair.get_mut(1) {
            *to = ((3 * this + after + 7) >> 4) as u8;
        }
        (before, this) = (this, after);
    }
}
