//! A font of Linux's console: how setfont reads one from a file, joins and
//! doubles fonts, and writes the one in use. bu-psf knows the PSF container.
//! The other forms, the limits, and the words are those that kbd's setfont was
//! seen to use.
use bu_psf::{Fault, Form, Table};
use bu_sys::console::{Bitmap, FontSize, FONT_MAX};

/// The most rows of a cell in the files that have no header.
const CELL: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Font {
    pub shape: Bitmap,
    /// What each glyph stands for. Only a PSF font without one has `Some` of
    /// an empty table; the other forms have none.
    pub table: Option<Table>,
}

/// Why a file is no font for the console: the lines to print, and whether the
/// command line was at fault, which did not say which font of a file to load.
#[derive(Debug, Eq, PartialEq)]
pub struct Bad {
    pub lines: Vec<String>,
    pub usage: bool,
}

fn bad(lines: impl IntoIterator<Item = String>) -> Bad {
    Bad {
        lines: lines.into_iter().collect(),
        usage: false,
    }
}

fn shape(width: u32, height: u32, glyphs: Vec<u8>) -> Result<Bitmap, Bad> {
    let most = FONT_MAX;
    if height == 0 || height > most.height {
        let limit = most.height;
        return Err(bad([format!(
            "Bad character height {height} (limit is {limit})"
        )]));
    }
    if width == 0 || width > most.width {
        let limit = most.width;
        return Err(bad([format!(
            "Bad character width {width} (limit is {limit})"
        )]));
    }
    let cell = width.div_ceil(8) as usize * height as usize;
    let count = (glyphs.len() / cell) as u32;
    let size = FontSize {
        width,
        height,
        count,
    };
    Ok(Bitmap { size, glyphs })
}

/// The first `rows` bytes of each cell.
fn cut(cells: &[u8], rows: usize) -> Vec<u8> {
    let cells = cells.chunks_exact(CELL);
    cells.flat_map(|cell| &cell[..rows]).copied().collect()
}

/// Read a font. `size` is the one that -8, -14, or -16 asks for of a file that
/// has more than one.
pub fn read(data: &[u8], size: Option<u32>) -> Result<Font, Bad> {
    const SIZE: &str = "Bad input file size";
    let version = data.get(4..8).filter(|v| **v != [0; 4]);
    let fault = match bu_psf::decode(data) {
        Err(Fault::Magic) => return bare(data, size),
        Ok(_) if data[0] == 0x72 && version.is_some() => {
            let version = u32::from_le_bytes(data[4..8].try_into().expect("four bytes"));
            format!("Unsupported psf version ({version})")
        }
        Ok(font) => {
            let mut shape = shape(font.width, font.height, Vec::new())?;
            let cell = shape.pitch() * font.height as usize;
            if font.size >= cell {
                for glyph in font.glyphs.chunks_exact(font.size) {
                    shape.glyphs.extend_from_slice(&glyph[..cell]);
                }
                shape.size.count = font.count as u32;
                let table = Some(font.table.unwrap_or_default());
                return Ok(Font { shape, table });
            }
            let size = font.size;
            format!("a glyph of {cell} bytes does not fit its {size}")
        }
        // A header that says nothing is there.
        Err(Fault::Length(_)) if zero(data, 3, 20..24) => "zero input character size?".to_owned(),
        Err(Fault::Length(_)) if zero(data, usize::MAX, 16..20) => {
            "zero input font length?".to_owned()
        }
        Err(fault) => fault.to_string(),
    };
    Err(bad([fault, SIZE.to_owned()]))
}

/// Whether a field of a PSF font is 0: the byte at `first` of the first form,
/// or the bytes `second` of the second.
fn zero(data: &[u8], first: usize, second: std::ops::Range<usize>) -> bool {
    match data[0] {
        0x36 => data.get(first) == Some(&0),
        _ => data[second].iter().all(|byte| *byte == 0),
    }
}

/// Read a file that has no header: the glyphs alone, or a code page file, which
/// has the same glyphs with 16, 14, and 8 rows.
fn bare(data: &[u8], size: Option<u32>) -> Result<Font, Bad> {
    const PAGES: [(u32, usize); 3] = [(16, 40), (14, 4142), (8, 7732)];
    let shape = if data.len() == 9780 {
        let Some(size) = size else {
            return Err(Bad {
                lines: vec![
                    "This file contains 3 fonts: 8x8, 8x14 and 8x16. Please indicate".to_owned(),
                    "using an option -8 or -14 or -16 which one you want loaded.".to_owned(),
                ],
                usage: true,
            });
        };
        let Some((_, start)) = PAGES.iter().find(|(rows, _)| *rows == size) else {
            return Err(Bad {
                lines: vec![format!(
                    "You asked for font size {size}, but only 8, 14, 16 are possible here."
                )],
                usage: true,
            });
        };
        let glyphs = &data[*start..start + 256 * size as usize];
        shape(8, size, glyphs.to_vec())?
    } else if data.len() == 512 * CELL * 2 {
        // What an old restorefont saves: 512 glyphs in cells of 32 rows, of
        // which 16 are used, and as much again.
        shape(8, 16, cut(&data[..512 * CELL], 16))?
    } else if data.len() % 256 == 0 {
        shape(8, (data.len() / 256) as u32, data.to_vec())?
    } else {
        return Err(bad(["Bad input file size".to_owned()]));
    };
    Ok(Font { shape, table: None })
}

/// Whether `data` is taken for the file of an old restorefont.
pub fn restorefont(data: &[u8]) -> bool {
    data.len() == 512 * CELL * 2 && bu_psf::decode(data) == Err(Fault::Magic)
}

impl Font {
    /// Add the glyphs of `next`, which has the same size, after these.
    pub fn join(&mut self, next: Font) {
        let mut table = self.table.take().unwrap_or_default();
        table.resize(self.shape.size.count as usize, Vec::new());
        table.extend(next.table.unwrap_or_default());
        self.table = Some(table);
        self.shape.glyphs.extend(next.shape.glyphs);
        self.shape.size.count += next.shape.size.count;
    }

    /// Whether a glyph has no dot.
    pub fn blank(&self, position: usize) -> bool {
        let cell = self.shape.pitch() * self.shape.size.height as usize;
        let glyph = self.shape.glyphs.chunks_exact(cell).nth(position);
        glyph.is_none_or(|glyph| glyph.iter().all(|row| *row == 0))
    }

    /// The characters that the console can map, each with its position. It has
    /// no sequences and nothing past U+ffff, and the last glyph for a
    /// character is the one it shows.
    pub fn pairs(&self) -> Vec<[u16; 2]> {
        let mut pairs = std::collections::BTreeMap::new();
        for (position, entries) in self.table.iter().flatten().enumerate() {
            for entry in entries.iter().filter(|entry| entry.len() == 1) {
                if let Ok(character) = u16::try_from(entry[0]) {
                    pairs.insert(character, position as u16);
                }
            }
        }
        pairs.into_iter().map(|(c, p)| [c, p]).collect()
    }
}

/// Twice as many dots each way.
pub fn double(from: &Bitmap) -> Bitmap {
    let size = FontSize {
        width: 2 * from.size.width,
        height: 2 * from.size.height,
        ..from.size
    };
    let mut to = Bitmap {
        size,
        glyphs: Vec::new(),
    };
    let pitch = to.pitch();
    for row in from.glyphs.chunks_exact(from.pitch()) {
        let wide = row.iter().flat_map(|byte| {
            let bits = (0..8).filter(|bit| byte >> bit & 1 != 0);
            bits.fold(0u16, |wide, bit| wide | 3 << (2 * bit))
                .to_be_bytes()
        });
        let wide: Vec<u8> = wide.take(pitch).collect();
        to.glyphs.extend_from_slice(&wide);
        to.glyphs.extend_from_slice(&wide);
    }
    to
}

/// The file for a font of the console, with the characters of `map` or
/// without a table. It is in PSF's first form where that can hold it.
pub fn write(font: &Bitmap, map: Option<&[[u16; 2]]>) -> Vec<u8> {
    let count = font.size.count as usize;
    let table = map.map(|pairs| {
        let mut table: Table = vec![Vec::new(); count];
        for &[character, position] in pairs {
            // A position past the font's end shows nothing.
            if let Some(entries) = table.get_mut(usize::from(position)) {
                entries.push(vec![character.into()]);
            }
        }
        table
    });
    // The first form's table uses these two values as marks.
    let marks = |table: &Table| table.iter().flatten().any(|entry| entry[0] >= 0xfffe);
    let first = font.size.width == 8
        && font.size.height <= 32
        && matches!(count, 256 | 512)
        && !table.as_ref().is_some_and(marks);
    bu_psf::encode(&bu_psf::Font {
        form: if first { Form::One } else { Form::Two },
        width: font.size.width,
        height: font.size.height,
        size: font.pitch() * font.size.height as usize,
        glyphs: font.glyphs.clone(),
        count,
        table,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(font: &Font) -> (u32, u32, u32) {
        let size = font.shape.size;
        (size.width, size.height, size.count)
    }

    #[test]
    fn a_code_page_file_has_three_fonts() {
        let mut page = vec![0; 9780];
        page[40 + 16..][..16].fill(16);
        page[4142 + 14..][..14].fill(14);
        page[7732 + 8..][..8].fill(8);
        for rows in [8, 14, 16] {
            let font = read(&page, Some(rows)).unwrap();
            assert_eq!(size(&font), (8, rows, 256));
            let rows = rows as usize;
            assert!(font.shape.glyphs[rows..2 * rows]
                .iter()
                .all(|row| *row == rows as u8));
            assert!(font.blank(0) && font.blank(2) && !font.blank(1));
        }
        assert!(read(&page, None).unwrap_err().usage);
        assert!(read(&page, Some(9)).unwrap_err().usage);
    }

    #[test]
    fn a_file_without_a_header_is_told_by_its_length() {
        assert_eq!(size(&read(&[0; 256 * 14], None).unwrap()), (8, 14, 256));
        let mut old = vec![0; 32768];
        old[32..48].fill(7);
        let font = read(&old, None).unwrap();
        assert_eq!(size(&font), (8, 16, 512));
        assert_eq!(font.shape.glyphs[16..32], [7; 16]);
        assert!(restorefont(&old));
        for length in [0, 1, 257, 256 * 129] {
            assert!(!read(&vec![0; length], None).unwrap_err().usage);
        }
    }

    #[test]
    fn a_doubled_glyph_keeps_its_dots() {
        let from = Bitmap {
            size: FontSize {
                width: 12,
                height: 1,
                count: 2,
            },
            glyphs: vec![0b1010_0001, 0b1001_0000, 0, 0b0001_0000],
        };
        let to = double(&from);
        assert_eq!((to.size.width, to.size.height, to.size.count), (24, 2, 2));
        let first = [0b1100_1100, 0b0000_0011, 0b1100_0011];
        assert_eq!(to.glyphs[..6], [first, first].concat());
        assert_eq!(to.glyphs[6..], [0, 0, 0b11, 0, 0, 0b11]);
    }

    #[test]
    fn joined_fonts_keep_their_tables_in_step() {
        let font = |table| Font {
            shape: Bitmap {
                size: FontSize {
                    width: 8,
                    height: 1,
                    count: 2,
                },
                glyphs: vec![1, 2],
            },
            table: Some(table),
        };
        // The first has no table, so the second's still starts at 2.
        let mut whole = font(Vec::new());
        whole.join(font(vec![
            vec![vec![0x41]],
            vec![vec![0x42], vec![0x43, 0x301], vec![0x1f600]],
        ]));
        assert_eq!(whole.shape.size.count, 4);
        assert_eq!(whole.pairs(), [[0x41, 2], [0x42, 3]]);
    }

    #[test]
    fn a_saved_font_is_read_back() {
        let shape = |width: u32, count: u32| Bitmap {
            size: FontSize {
                width,
                height: 2,
                count,
            },
            glyphs: vec![5; (width.div_ceil(8) * 2 * count) as usize],
        };
        // The position 300 is not in the font.
        let map = [[0x41, 1], [0x42, 300]];
        for (shape, form) in [(shape(8, 256), 0x36), (shape(12, 256), 0x72)] {
            let file = write(&shape, Some(&map));
            assert_eq!(file[0], form);
            let font = read(&file, None).unwrap();
            assert_eq!(font.shape, shape);
            assert_eq!(font.pairs(), [[0x41, 1]]);
        }
        let file = write(&shape(8, 256), Some(&[[0xffff, 1]]));
        assert_eq!(read(&file, None).unwrap().pairs(), [[0xffff, 1]]);
    }
}
