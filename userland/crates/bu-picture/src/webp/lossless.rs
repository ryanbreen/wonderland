//! The lossless pictures of WebP: RFC 9649 section 3.
use crate::{grow, Error, Pixel, Result, ENDS};

const BROKEN: Error = Error("the picture is damaged");
const MANY: Error = Error("the codes of the picture take too much memory");
const NOTHING: Pixel = [0; 4];
/// How many symbols each of the five codes of a group has, without the color cache.
const SYMBOLS: [usize; 5] = [256 + 24, 256, 256, 256, 40];
/// Section 3.7.2.1.2.
pub const ORDER: [usize; 19] = [
    17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];
/// How many columns to the left and rows up the first 120 distances lead: Figure 20.
const NEAR: [(i8, i8); 120] = [
    (0, 1),
    (1, 0),
    (1, 1),
    (-1, 1),
    (0, 2),
    (2, 0),
    (1, 2),
    (-1, 2),
    (2, 1),
    (-2, 1),
    (2, 2),
    (-2, 2),
    (0, 3),
    (3, 0),
    (1, 3),
    (-1, 3),
    (3, 1),
    (-3, 1),
    (2, 3),
    (-2, 3),
    (3, 2),
    (-3, 2),
    (0, 4),
    (4, 0),
    (1, 4),
    (-1, 4),
    (4, 1),
    (-4, 1),
    (3, 3),
    (-3, 3),
    (2, 4),
    (-2, 4),
    (4, 2),
    (-4, 2),
    (0, 5),
    (3, 4),
    (-3, 4),
    (4, 3),
    (-4, 3),
    (5, 0),
    (1, 5),
    (-1, 5),
    (5, 1),
    (-5, 1),
    (2, 5),
    (-2, 5),
    (5, 2),
    (-5, 2),
    (4, 4),
    (-4, 4),
    (3, 5),
    (-3, 5),
    (5, 3),
    (-5, 3),
    (0, 6),
    (6, 0),
    (1, 6),
    (-1, 6),
    (6, 1),
    (-6, 1),
    (2, 6),
    (-2, 6),
    (6, 2),
    (-6, 2),
    (4, 5),
    (-4, 5),
    (5, 4),
    (-5, 4),
    (3, 6),
    (-3, 6),
    (6, 3),
    (-6, 3),
    (0, 7),
    (7, 0),
    (1, 7),
    (-1, 7),
    (5, 5),
    (-5, 5),
    (7, 1),
    (-7, 1),
    (4, 6),
    (-4, 6),
    (6, 4),
    (-6, 4),
    (2, 7),
    (-2, 7),
    (7, 2),
    (-7, 2),
    (3, 7),
    (-3, 7),
    (7, 3),
    (-7, 3),
    (5, 6),
    (-5, 6),
    (6, 5),
    (-6, 5),
    (8, 0),
    (4, 7),
    (-4, 7),
    (7, 4),
    (-7, 4),
    (8, 1),
    (8, 2),
    (6, 6),
    (-6, 6),
    (8, 3),
    (5, 7),
    (-5, 7),
    (7, 5),
    (-7, 5),
    (8, 4),
    (6, 7),
    (-6, 7),
    (7, 6),
    (-7, 6),
    (8, 5),
    (7, 7),
    (-7, 7),
    (8, 6),
    (8, 7),
];

pub fn size(body: &[u8]) -> Option<(usize, usize)> {
    let head = body.first_chunk::<5>()?;
    if head[0] != 0x2f || head[4] >> 5 != 0 {
        return None;
    }
    let bits = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    Some(((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1))
}

/// The bits of the picture, the lowest of each byte first.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    hold: u64,
    count: u32,
    missing: u32,
}
impl Bits<'_> {
    /// Have at least 32 bits, or as many as are left with zeros behind them.
    #[inline(always)]
    fn fill(&mut self) {
        if self.count >= 32 {
            return;
        }
        if let Some(next) = self
            .bytes
            .get(self.at..)
            .and_then(|rest| rest.first_chunk::<4>())
        {
            self.hold |= u64::from(u32::from_le_bytes(*next)) << self.count;
            self.at += 4;
            self.count += 32;
            return;
        }
        while self.count < 32 {
            match self.bytes.get(self.at) {
                Some(byte) => {
                    self.hold |= u64::from(*byte) << self.count;
                    self.at += 1;
                }
                None => self.missing = self.missing.saturating_add(8),
            }
            self.count += 8;
        }
    }
    #[inline(always)]
    fn pull(&mut self, count: u32) -> usize {
        let value = self.hold & ((1 << count) - 1);
        self.hold >>= count;
        self.count -= count;
        value as usize
    }
    #[inline(always)]
    fn take(&mut self, count: u32) -> usize {
        self.fill();
        self.pull(count)
    }
    fn check(&self) -> Result<()> {
        match self.missing > self.count {
            true => Err(ENDS),
            false => Ok(()),
        }
    }
    /// A number of which the code only says how large it is: section 3.6.2.2.
    #[inline(always)]
    fn number(&mut self, code: usize) -> usize {
        if code < 4 {
            return code + 1;
        }
        let extra = (code as u32 - 2) >> 1;
        self.fill();
        ((2 + (code & 1)) << extra) + self.pull(extra) + 1
    }
}

const QUICK: u32 = 8;
/// A file can have very many codes, and each of them can name long ones in a few bytes. All that
/// belong to one picture may take two bytes for a pixel, and as many more as this.
const CODES: usize = 4 << 20;
type Entry = (u16, u8);
/// A prefix code. The bits of a code come from its first one on.
struct Code {
    /// Symbol and length for the next bits, or where the rest of longer codes is looked up.
    table: Vec<Entry>,
    /// How many bits find the first entry: eight, or as many as the longest code has.
    quick: u32,
}
impl Code {
    /// Build one from its lengths, which must leave no code open: section 3.7.2.1.
    fn new(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0u32; 16];
        lengths
            .iter()
            .for_each(|length| counts[usize::from(*length)] += 1);
        counts[0] = 0;
        let used: u32 = counts.iter().sum();
        if used <= 1 {
            // It takes no bits at all.
            let only = lengths.iter().position(|length| *length > 0).unwrap_or(0);
            let table = vec![(only as u16, 0)];
            return Ok(Self { table, quick: 0 });
        }
        let mut next = [0u32; 16];
        let mut code = 0;
        for length in 1..16 {
            code = (code + counts[length - 1]) << 1;
            next[length] = code;
        }
        if next[15] + counts[15] != 1 << 15 {
            return Err(Error("a code of the picture is not complete"));
        }
        let longest = (1..16)
            .rev()
            .find(|length| counts[*length] > 0)
            .unwrap_or(1) as u32;
        let quick = longest.min(QUICK);
        let codes = lengths
            .iter()
            .enumerate()
            .filter(|(_, length)| **length > 0);
        let codes = codes.map(|(symbol, length)| {
            let code = next[usize::from(*length)];
            next[usize::from(*length)] += 1;
            let code = (code.reverse_bits() >> (32 - u32::from(*length))) as usize;
            (code, symbol as u16, *length)
        });
        let codes: Vec<(usize, u16, u8)> = codes.collect();
        // Each start of longer codes has a table of its own, which is as large as the longest one
        // of these needs it.
        let mut longer = [0u8; 1 << QUICK];
        for (code, _, length) in &codes {
            let own = &mut longer[code & ((1 << QUICK) - 1)];
            *own = length.saturating_sub(QUICK as u8).max(*own);
        }
        let longer_ones = longer.iter().filter(|more| **more > 0);
        let size = longer_ones.map(|more| 1usize << more).sum::<usize>();
        let mut table = Vec::with_capacity((1 << quick) + size);
        table.resize(1 << quick, (0, 0));
        for (code, symbol, length) in codes {
            let entry = (symbol, length);
            let length = u32::from(length);
            if length <= QUICK {
                let places = (code..1 << quick).step_by(1 << length);
                places.for_each(|at| table[at] = entry);
                continue;
            }
            let first = code & ((1 << QUICK) - 1);
            let more = longer[first];
            if table[first].1 == 0 {
                // All of them together have fewer entries than a number of 16 bits can say.
                table[first] = (table.len() as u16, QUICK as u8 + more | 0x80);
                table.resize(table.len() + (1 << more), (0, 0));
            }
            let start = usize::from(table[first].0);
            let places = (code >> QUICK..1 << more).step_by(1 << (length - QUICK));
            places.for_each(|at| table[start + at] = entry);
        }
        Ok(Self { table, quick })
    }
    /// The next symbol. At least 15 bits must be there.
    #[inline(always)]
    fn next(&self, bits: &mut Bits) -> usize {
        let (mut symbol, mut length) = self.table[(bits.hold & ((1 << self.quick) - 1)) as usize];
        if length & 0x80 != 0 {
            let more = u32::from(length & 0x7f) - QUICK;
            let rest = (bits.hold >> QUICK & ((1 << more) - 1)) as usize;
            (symbol, length) = self.table[usize::from(symbol) + rest];
        }
        bits.pull(u32::from(length));
        symbol.into()
    }
}

fn read_code(bits: &mut Bits, count: usize) -> Result<Code> {
    let mut lengths = vec![0u8; count.max(256)];
    if bits.take(1) == 1 {
        let has_two = bits.take(1) == 1;
        let width = if bits.take(1) == 1 { 8 } else { 1 };
        lengths[bits.take(width)] = 1;
        if has_two {
            lengths[bits.take(8)] = 1;
        }
        lengths.truncate(count);
        return Code::new(&lengths);
    }
    let mut own = [0u8; 19];
    let given = 4 + bits.take(4);
    for place in &ORDER[..given] {
        own[*place] = bits.take(3) as u8;
    }
    let own = Code::new(&own)?;
    let mut left = match bits.take(1) {
        0 => count,
        _ => {
            let width = 2 + 2 * bits.take(3) as u32;
            2 + bits.take(width)
        }
    };
    if left > count {
        return Err(BROKEN);
    }
    let (mut at, mut last) = (0, 8);
    while at < count && left > 0 {
        left -= 1;
        bits.fill();
        let (length, times) = match own.next(bits) {
            16 => (last, 3 + bits.pull(2)),
            17 => (0, 3 + bits.pull(3)),
            18 => (0, 11 + bits.pull(7)),
            length => {
                if length != 0 {
                    last = length as u8;
                }
                (length as u8, 1)
            }
        };
        let own = lengths[..count].get_mut(at..at + times).ok_or(BROKEN)?;
        own.fill(length);
        at += times;
    }
    bits.check()?;
    Code::new(&lengths[..count])
}

/// The five codes for one kind of place.
struct Group([Code; 5]);

fn smaller(size: usize, bits: usize) -> usize {
    size.div_ceil(1 << bits)
}

/// An image in the image: section 3.6.2. Only the main one may have more than one group.
fn image(bits: &mut Bits, width: usize, height: usize, is_main: bool) -> Result<Vec<Pixel>> {
    let cache_bits = match bits.take(1) {
        0 => 0,
        _ => match bits.take(4) as u32 {
            size @ 1..=11 => size,
            _ => return Err(BROKEN),
        },
    };
    let mut cache = match cache_bits {
        0 => Vec::new(),
        size => vec![NOTHING; 1 << size],
    };
    let mut count = 1;
    let mut places = Vec::new();
    let mut place_bits = 0;
    if is_main && bits.take(1) == 1 {
        place_bits = bits.take(3) + 2;
        let (wide, high) = (smaller(width, place_bits), smaller(height, place_bits));
        places = image(bits, wide, high, false)?
            .iter()
            .map(|pixel| usize::from(pixel[0]) << 8 | usize::from(pixel[1]))
            .collect();
        // A group that no place has still stands in the file. Each takes at least 15 bits.
        count = places.iter().max().map_or(1, |most: &usize| most + 1);
        if count > bits.bytes.len() {
            return Err(BROKEN);
        }
    }
    // Those that no place has are read and forgotten.
    let mut is_used = vec![places.is_empty(); count];
    places.iter().for_each(|place| is_used[*place] = true);
    let total = width * height;
    let mut left = (CODES + 2 * total)
        .checked_sub(count * size_of::<Option<Group>>())
        .ok_or(MANY)?;
    let mut groups: Vec<Option<Group>> = Vec::with_capacity(count);
    for is_used in is_used {
        let mut codes = Vec::with_capacity(5);
        for (at, count) in SYMBOLS.iter().enumerate() {
            let more = if at == 0 { cache.len() } else { 0 };
            let code = read_code(bits, count + more)?;
            if is_used {
                let size = code.table.len() * size_of::<Entry>();
                left = left.checked_sub(size).ok_or(MANY)?;
            }
            codes.push(code);
        }
        let group = <[Code; 5]>::try_from(codes).map_err(|_| BROKEN)?;
        groups.push(is_used.then_some(Group(group)));
    }
    // A picture of one color takes no bits at all, so that the size of the data says nothing.
    let mut out: Vec<Pixel> = Vec::new();
    let mut cached = 0;
    let wide = smaller(width, place_bits);
    let mut group = groups[0].as_ref();
    // Where the codes can become others.
    let mut change = 0;
    let hash = |pixel: Pixel| {
        let color = u32::from_be_bytes([pixel[3], pixel[0], pixel[1], pixel[2]]);
        (color.wrapping_mul(0x1e35_a7bd) >> (32 - cache_bits)) as usize
    };
    while out.len() < total {
        if out.len() >= change {
            bits.check()?;
            let (x, y) = (out.len() % width, out.len() / width);
            change = (y + 1) * width;
            // A copy can go on behind the end of a row.
            let more = (total - out.len()).min(width + 4096);
            grow(&mut out, more, total);
            if !places.is_empty() {
                let block = x >> place_bits;
                group = groups[places[(y >> place_bits) * wide + block]].as_ref();
                change = change.min(y * width + ((block + 1) << place_bits));
            }
        }
        let Some(Group([green, red, blue, alpha, distance])) = group else {
            return Err(BROKEN);
        };
        bits.fill();
        let symbol = green.next(bits);
        if symbol < 256 {
            let red = red.next(bits) as u8;
            bits.fill();
            let blue = blue.next(bits) as u8;
            let alpha = alpha.next(bits) as u8;
            out.push([red, symbol as u8, blue, alpha]);
        } else if symbol < 256 + 24 {
            let length = bits.number(symbol - 256);
            bits.fill();
            let code = distance.next(bits);
            let far = bits.number(code);
            let far = match NEAR.get(far - 1) {
                Some((left, up)) => {
                    let far = isize::from(*left) + isize::from(*up) * width as isize;
                    far.max(1) as usize
                }
                None => far - NEAR.len(),
            };
            let from = out.len().checked_sub(far).ok_or(BROKEN)?;
            let length = length.min(total - out.len());
            if far >= length {
                out.extend_from_within(from..from + length);
            } else {
                for at in from..from + length {
                    out.push(out[at]);
                }
            }
        } else {
            // All that came so far is in the cache before anything is taken from it.
            for pixel in &out[cached..] {
                cache[hash(*pixel)] = *pixel;
            }
            cached = out.len();
            out.push(cache[symbol - 256 - 24]);
        }
    }
    bits.check()?;
    Ok(out)
}

/// What was done to the pixels, and has to be undone.
enum Step {
    Predict(usize, Vec<Pixel>),
    Color(usize, Vec<Pixel>),
    Green,
    /// The width of the picture before several places went into one, how many bits that took
    /// off, and the colors.
    Index(usize, usize, Vec<Pixel>),
}

/// Read a picture without the head that says how large it is.
pub fn read(body: &[u8], width: usize, height: usize) -> Result<Vec<Pixel>> {
    let mut bits = Bits {
        bytes: body,
        at: 0,
        hold: 0,
        count: 0,
        missing: 0,
    };
    let mut steps = Vec::new();
    let mut wide = width;
    let mut seen = [false; 4];
    while bits.take(1) == 1 {
        let kind = bits.take(2);
        if std::mem::replace(&mut seen[kind], true) {
            return Err(BROKEN);
        }
        steps.push(match kind {
            0 | 1 => {
                let size = bits.take(3) + 2;
                let own = image(&mut bits, smaller(wide, size), smaller(height, size), false)?;
                match kind {
                    0 => Step::Predict(size, own),
                    _ => Step::Color(size, own),
                }
            }
            2 => Step::Green,
            _ => {
                let count = bits.take(8) + 1;
                let mut colors = image(&mut bits, count, 1, false)?;
                for at in 1..count {
                    colors[at] = plus(colors[at], colors[at - 1]);
                }
                let packed = match count {
                    1..=2 => 3,
                    3..=4 => 2,
                    5..=16 => 1,
                    _ => 0,
                };
                // An index without a color is one of nothing.
                colors.resize(256, NOTHING);
                let before = wide;
                wide = smaller(wide, packed);
                Step::Index(before, packed, colors)
            }
        });
    }
    let mut pixels = image(&mut bits, wide, height, true)?;
    for step in steps.iter().rev() {
        match step {
            Step::Green => {
                for pixel in &mut pixels {
                    let [red, green, blue, alpha] = *pixel;
                    *pixel = [
                        red.wrapping_add(green),
                        green,
                        blue.wrapping_add(green),
                        alpha,
                    ];
                }
            }
            Step::Predict(size, modes) => predict(&mut pixels, wide, *size, modes)?,
            Step::Color(size, own) => {
                let across = smaller(wide, *size);
                for (y, row) in pixels.chunks_exact_mut(wide).enumerate() {
                    let own = &own[(y >> size) * across..];
                    for (row, own) in row.chunks_mut(1 << size).zip(own) {
                        recolor(row, own);
                    }
                }
            }
            Step::Index(before, 0, colors) => {
                wide = *before;
                for pixel in &mut pixels {
                    *pixel = colors[usize::from(pixel[1])];
                }
            }
            Step::Index(before, packed, colors) => {
                let mut out = Vec::with_capacity(before * height);
                let each = 8 >> packed;
                for row in pixels.chunks_exact(wide) {
                    out.extend((0..*before).map(|x| {
                        let shift = (x & ((1 << packed) - 1)) * each;
                        let place = row[x >> packed][1] >> shift & ((1u16 << each) - 1) as u8;
                        colors[usize::from(place)]
                    }));
                }
                (wide, pixels) = (*before, out);
            }
        }
    }
    Ok(pixels)
}

#[inline(always)]
fn plus(one: Pixel, other: Pixel) -> Pixel {
    std::array::from_fn(|at| one[at].wrapping_add(other[at]))
}
/// Undo the change of the colors in one block of a row: section 3.5.2.
#[inline(always)]
fn recolor(row: &mut [Pixel], own: &Pixel) {
    let [red_to_blue, green_to_blue, green_to_red, _] = own.map(|value| i32::from(value as i8));
    let part = |share: i32, value: u8| share.wrapping_mul(i32::from(value as i8)) >> 5;
    for pixel in row {
        let [red, green, blue, alpha] = *pixel;
        let red = red.wrapping_add(part(green_to_red, green) as u8);
        let blue = blue
            .wrapping_add(part(green_to_blue, green) as u8)
            .wrapping_add(part(red_to_blue, red) as u8);
        *pixel = [red, green, blue, alpha];
    }
}

#[inline(always)]
fn mean(one: Pixel, other: Pixel) -> Pixel {
    std::array::from_fn(|at| (one[at] & other[at]).wrapping_add((one[at] ^ other[at]) >> 1))
}
/// Undo the predictions: section 3.5.1.
fn predict(pixels: &mut [Pixel], width: usize, size: usize, modes: &[Pixel]) -> Result<()> {
    let across = smaller(width, size);
    let mut before = [0, 0, 0, 255];
    for pixel in &mut pixels[..width] {
        *pixel = plus(*pixel, before);
        before = *pixel;
    }
    for y in 1..pixels.len() / width {
        let (above, rest) = pixels.split_at_mut(y * width);
        let above = &above[(y - 1) * width..];
        let row = &mut rest[..width];
        row[0] = plus(row[0], above[0]);
        let first = row[0];
        let modes = &modes[(y >> size) * across..][..across];
        for (block, mode) in modes.iter().enumerate() {
            let (start, end) = ((block << size).max(1), ((block + 1) << size).min(width));
            // The pixel above and to the right of the last one is the first one of its own row.
            let right = |x: usize| *above.get(x + 1).unwrap_or(&first);
            let mut left = *row.get(start - 1).ok_or(BROKEN)?;
            macro_rules! go {
                ($($x:ident, $left:ident => $guess:expr),*) => {$(
                    for $x in start..end {
                        let $left = left;
                        left = plus(row[$x], $guess);
                        row[$x] = left;
                    }
                )*};
            }
            match mode[1] & 15 {
                1 => go!(_x, left => left),
                2 => go!(x, _left => above[x]),
                3 => go!(x, _left => right(x)),
                4 => go!(x, _left => above[x - 1]),
                5 => go!(x, left => mean(mean(left, right(x)), above[x])),
                6 => go!(x, left => mean(left, above[x - 1])),
                7 => go!(x, left => mean(left, above[x])),
                8 => go!(x, _left => mean(above[x - 1], above[x])),
                9 => go!(x, _left => mean(above[x], right(x))),
                10 => go!(x, left => mean(mean(left, above[x - 1]), mean(above[x], right(x)))),
                11 => go!(x, left => select(left, above[x], above[x - 1])),
                12 => go!(x, left => whole(left, above[x], above[x - 1])),
                13 => go!(x, left => half(mean(left, above[x]), above[x - 1])),
                // 14 and 15 are not in the text. Black is what 0 says.
                _ => go!(_x, _left => [0, 0, 0, 255]),
            }
        }
    }
    Ok(())
}
#[inline(always)]
fn select(left: Pixel, above: Pixel, corner: Pixel) -> Pixel {
    // The guess is left + above - corner, so its distance to the one is that of the other to the
    // corner.
    let far = |one: Pixel| {
        let sum = |sum: u16, at: usize| sum.wrapping_add(one[at].abs_diff(corner[at]).into());
        (0..4).fold(0u16, sum)
    };
    if far(above) < far(left) {
        left
    } else {
        above
    }
}
#[inline(always)]
fn whole(left: Pixel, above: Pixel, corner: Pixel) -> Pixel {
    std::array::from_fn(|at| {
        let sum = i16::from(left[at]).wrapping_add(above[at].into());
        sum.wrapping_sub(corner[at].into()).clamp(0, 255) as u8
    })
}
#[inline(always)]
fn half(mean: Pixel, corner: Pixel) -> Pixel {
    std::array::from_fn(|at| {
        let mean = i16::from(mean[at]);
        let more = mean.wrapping_sub(corner[at].into()) / 2;
        mean.wrapping_add(more).clamp(0, 255) as u8
    })
}

#[test]
fn each_code_finds_its_symbol() {
    let mut random = bu_damage::Random(3);
    for _ in 0..300 {
        // A tree whose leaves split at random, the first one most often.
        let mut lengths = vec![1u8, 1];
        let count = 2 + random.below(600);
        while lengths.len() < count {
            let at = random.below(lengths.len()) * random.below(3).min(1);
            if lengths[at] < 15 {
                lengths[at] += 1;
                lengths.push(lengths[at]);
            }
        }
        let code = Code::new(&lengths).unwrap();
        assert_eq!(code.table.len(), code.table.capacity());
        // The codes of one length follow each other, and the shorter ones come first.
        let mut next = 0u32;
        for length in 1..16 {
            next <<= 1;
            let own = lengths.iter().enumerate();
            for (symbol, _) in own.filter(|(_, own)| **own == length) {
                let length = u32::from(length);
                let junk = random.next() << length;
                let mut bits = Bits {
                    bytes: &[],
                    at: 0,
                    hold: u64::from(next.reverse_bits() >> (32 - length)) | junk,
                    count: 64,
                    missing: 0,
                };
                assert_eq!(code.next(&mut bits), symbol);
                assert_eq!(bits.count, 64 - length);
                next += 1;
            }
        }
    }
}
