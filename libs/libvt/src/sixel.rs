//! Pictures as sixels: bands of six rows of pixels, where a character stands for the six of one column (VT330/VT340
//! Programmer Reference Manual, volume 2, chapter 14). One comes from a program, and goes to a terminal in rows of cells.
use alloc::{string::String, vec, vec::Vec};
use core::fmt::Write;

/// The registers of a VT340 at its start, in percent of red, green, and blue.
const COLORS: [[u16; 3]; 16] = [
    [0, 0, 0], [20, 20, 80], [80, 13, 13], [20, 80, 20], [80, 20, 80], [20, 80, 80], [80, 80, 20], [53, 53, 53],
    [26, 26, 26], [33, 33, 60], [60, 26, 26], [33, 60, 33], [60, 33, 60], [33, 60, 60], [60, 60, 33], [80, 80, 80],
];
/// A program can name so many, and a terminal is asked for no more than the fewer.
const REGISTERS: usize = 1024;
const OUTSIDE: usize = 256;
/// No side is counted further, and no picture makes more work than this.
const LONGEST: usize = 1 << 16;
const MOST_WORK: usize = 1 << 27;

/// A color as programs give it: 1 for hue, lightness, and saturation, or 2 for red, green, and blue, and the three.
type Color = [u16; 4];

#[derive(Debug, PartialEq, Eq)]
pub struct Picture {
    /// In pixels.
    width: usize,
    height: usize,
    /// The size of a cell of the pane that it was made for.
    cell: (usize, usize),
    /// How many columns and rows it has.
    pub cells: (usize, usize),
    /// For each pixel 0, or the place of its color and 1.
    pixels: Vec<u16>,
    colors: Vec<Color>,
}

enum Part {
    Size(usize, usize),
    Use(usize),
    Define(usize, Color),
    /// So many columns with these bits, of which the lowest is the pixel at the top.
    Draw(u8, usize),
    /// The next bits go over the same band, or to the next one.
    Again,
    Next,
}

/// Go through the parts of a picture. What nobody knows is left out.
fn read(mut data: &[u8], each: &mut dyn FnMut(Part)) {
    let mut count = 1;
    while let Some((&byte, rest)) = data.split_first() {
        data = rest;
        if !matches!(byte, b'"' | b'#' | b'!') {
            match byte {
                b'?'..=b'~' => each(Part::Draw(byte - b'?', count)),
                b'$' => each(Part::Again),
                b'-' => each(Part::Next),
                _ => {}
            }
            count = 1;
            continue;
        }
        let (mut numbers, mut at) = ([0usize; 5], 0);
        while let Some((&next, rest)) = data.split_first().filter(|(next, _)| matches!(next, b'0'..=b'9' | b';')) {
            data = rest;
            if next == b';' { at += 1; } else if let Some(number) = numbers.get_mut(at) { *number = (*number * 10 + usize::from(next - b'0')).min(LONGEST); }
        }
        match (byte, at) {
            (b'"', 3..) => each(Part::Size(numbers[2], numbers[3])),
            (b'!', _) => count = numbers[0],
            (b'#', 4..) if numbers[0] < REGISTERS && matches!(numbers[1], 1 | 2) => {
                let part = |at: usize, most: usize| numbers[at].min(most) as u16;
                each(Part::Define(numbers[0], [part(1, 2), part(2, if numbers[1] == 1 { 360 } else { 100 }), part(3, 100), part(4, 100)]));
            }
            (b'#', 0) if numbers[0] < REGISTERS => each(Part::Use(numbers[0])),
            _ => {}
        }
    }
}

impl Picture {
    /// The picture of a control string, as far as it fits into so many columns and rows of cells. Of one that is too high the
    /// end is left, because a terminal scrolls.
    pub fn new(string: &[u8], most: (usize, usize), cell: (usize, usize)) -> Option<Self> {
        let begin = string.iter().position(|byte| !matches!(byte, b'0'..=b'9' | b';')).filter(|&at| string[at] == b'q')?;
        let data = &string[begin + 1..];
        let (mut given, mut width, mut height, mut x, mut band) = ((0, 0), 0, 0, 0, 0);
        read(data, &mut |part| match part {
            Part::Size(w, h) => given = (w, h),
            Part::Draw(bits, count) => {
                x = (x + count).min(LONGEST);
                width = width.max(x);
                if bits != 0 { height = height.max(band * 6 + 8 - bits.leading_zeros() as usize); }
            }
            Part::Again => x = 0,
            Part::Next => (x, band) = (0, band + 1),
            _ => {}
        });
        let width = width.max(given.0).min(most.0 * cell.0);
        let height = height.max(given.1.min(most.1 * cell.1));
        let above = height.div_ceil(cell.1).saturating_sub(most.1) * cell.1;
        let height = height - above;
        if width == 0 || height == 0 { return None; }
        let mut own = Self { width, height, cell, cells: (width.div_ceil(cell.0), height.div_ceil(cell.1)), pixels: vec![0; width * height], colors: Vec::new() };
        // Where the color of each register is in the list. One that is defined anew does not change what is drawn already.
        let mut places = vec![0; REGISTERS];
        let (mut register, mut x, mut top, mut work) = (0, 0usize, 0usize, 0);
        read(data, &mut |part| match part {
            Part::Size(..) => {}
            Part::Use(number) => register = number,
            Part::Define(number, color) => {
                register = number;
                if places[number] == 0 || own.colors[usize::from(places[number]) - 1] != color { places[number] = own.place(color); }
            }
            Part::Draw(bits, count) => {
                let end = (x + count).min(width);
                if bits != 0 && x < end && work < MOST_WORK {
                    if places[register] == 0 {
                        let [r, g, b] = COLORS.get(register).copied().unwrap_or_default();
                        places[register] = own.place([2, r, g, b]);
                    }
                    for y in (0..6).filter(|bit| bits >> bit & 1 != 0).filter_map(|bit| (top + bit).checked_sub(above)).filter(|&y| y < height) {
                        own.pixels[y * width + x..y * width + end].fill(places[register]);
                        work += end - x;
                    }
                }
                x = (x + count).min(LONGEST);
            }
            Part::Again => x = 0,
            Part::Next => (x, top) = (0, top + 6),
        });
        Some(own)
    }

    fn place(&mut self, color: Color) -> u16 {
        if self.colors.len() == usize::from(u16::MAX) { return u16::MAX; }
        self.colors.push(color);
        self.colors.len() as u16
    }

    /// How much memory it takes.
    pub fn bytes(&self) -> usize { self.pixels.len() * 2 + self.colors.len() * size_of::<Color>() }

    /// The control string that draws some rows of its cells on a terminal whose cells have another size.
    pub fn draw(&self, rows: core::ops::Range<usize>, cell: (usize, usize), out: &mut Vec<u8>) {
        let from = rows.start * self.cell.1;
        let height = (rows.end * self.cell.1).min(self.height).saturating_sub(from);
        let scaled = |n: usize, here: usize, there: usize| if here == there { n } else { (n * there).div_ceil(here) };
        let (w, h) = (scaled(self.width, self.cell.0, cell.0), scaled(height, self.cell.1, cell.1));
        // What the picture leaves open stays as it is.
        let mut text = String::new();
        let _ = write!(text, "\x1bP0;1q\"1;1;{w};{h}");
        // Which register has a color, and which color is in a register. The oldest one goes when all are taken.
        let (mut registers, mut taken, mut next) = (vec![None; self.colors.len()], [0; OUTSIDE], 0);
        let mut layers: Vec<(usize, Vec<u8>)> = Vec::new();
        let mut layer_of = vec![usize::MAX; self.colors.len()];
        for top in (0..h).step_by(6) {
            layers.clear();
            for y in top..(top + 6).min(h) {
                let row = (from + y * self.cell.1 / cell.1).min(self.height - 1) * self.width;
                for x in 0..w {
                    let color = self.pixels[row + if self.cell.0 == cell.0 { x } else { (x * self.cell.0 / cell.0).min(self.width - 1) }];
                    let Some(color) = usize::from(color).checked_sub(1) else { continue };
                    if layer_of[color] == usize::MAX {
                        layer_of[color] = layers.len();
                        layers.push((color, vec![0; w]));
                    }
                    layers[layer_of[color]].1[x] |= 1 << (y - top);
                }
            }
            if top > 0 { text.push('-'); }
            for (at, (color, bits)) in layers.iter().enumerate() {
                if at > 0 { text.push('$'); }
                layer_of[*color] = usize::MAX;
                match registers[*color] {
                    Some(register) => { let _ = write!(text, "#{register}"); }
                    None => {
                        if registers.get(taken[next]) == Some(&Some(next)) { registers[taken[next]] = None; }
                        (registers[*color], taken[next]) = (Some(next), *color);
                        let [kind, a, b, c] = self.colors[*color];
                        let _ = write!(text, "#{next};{kind};{a};{b};{c}");
                        next = (next + 1) % OUTSIDE;
                    }
                }
                let end = bits.iter().rposition(|&bits| bits != 0).map_or(0, |last| last + 1);
                for run in bits[..end].chunk_by(|a, b| a == b) {
                    let sign = char::from(b'?' + run[0]);
                    if run.len() > 3 { let _ = write!(text, "!{}{sign}", run.len()); } else { text.extend(run.iter().map(|_| sign)); }
                }
            }
        }
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(b"\x1b\\");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(string: &str, most: (usize, usize), rows: core::ops::Range<usize>, cell: (usize, usize)) -> String {
        let mut out = Vec::new();
        Picture::new(string.as_bytes(), most, (10, 20)).unwrap().draw(rows, cell, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_picture_is_drawn_as_it_came() {
        let all = (80, 24);
        // The usual registers, and another number for each one that is used.
        assert_eq!(drawn("q#2!5~#7;2;1;2;3!5~-#2@", all, 0..1, (10, 20)), "\x1bP0;1q\"1;1;10;7#0;2;80;13;13!5~$#1;2;1;2;3!5?!5~-#0@\x1b\\");
        // A register with another color than before.
        assert_eq!(drawn("0;1q#1;2;9;9;9~#1;2;8;8;8~", all, 0..1, (10, 20)), "\x1bP0;1q\"1;1;2;6#0;2;9;9;9~$#1;2;8;8;8?~\x1b\\");
        // Twice the size, and one row of two. What is wrong is left out.
        assert_eq!(drawn("q\"1;1;2;2#1;1;120;50;100 \x07@@$AA", all, 0..1, (20, 40)), "\x1bP0;1q\"1;1;4;4#0;1;120;50;100!4N\x1b\\");
        let bands = "#1!20~-".repeat(10);
        assert!(drawn(&["q", &bands].concat(), all, 1..2, (10, 20)).starts_with("\x1bP0;1q\"1;1;20;20#0;2;20;20;80!20~-"));
    }

    #[test]
    fn a_picture_that_is_too_big_is_cut() {
        let high: String = (0..40).map(|n| alloc::format!("#{n};2;{n};0;0!50~-")).collect();
        let picture = Picture::new(["q", &high].concat().as_bytes(), (3, 4), (10, 20)).unwrap();
        assert_eq!((picture.cells, picture.width, picture.height), ((3, 4), 30, 80));
        // The last row of pixels has the last color.
        assert_eq!(picture.colors[usize::from(picture.pixels[79 * 30]) - 1], [2, 39, 0, 0]);
        for nothing in ["q", "q#1", "q\"1;1;0;0", "x~", ""] { assert_eq!(Picture::new(nothing.as_bytes(), (3, 4), (10, 20)), None); }
        // Numbers without an end.
        assert_eq!(Picture::new(b"q\"1;1;99999999999;99999999999#99999999999999!99999999999999999999~", (3, 4), (10, 20)).unwrap().cells, (3, 4));
        // More colors than a terminal has registers.
        let many: String = (0..300).map(|n| alloc::format!("#{n};2;{};{};0@", n % 100, n / 100)).collect();
        let text = drawn(&["q", &many].concat(), (80, 24), 0..1, (10, 20));
        assert!(text.contains("#255;2;55;2;0!255?@$#0;2;56;2;0!256?@"), "{text}");
    }
}
