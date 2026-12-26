//! A console's tables as the text of keymaps(5).
use crate::{
    symbols::{expanded, latin_letter, meta, Encoding, ALT, HOLE, LETTER},
    KEYS, MODIFIERS,
};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

/// What the lines of a dump hold.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape {
    /// The shortest lines that say the same.
    #[default]
    Short,
    /// One line for a key, with a column for each map.
    Columns,
    /// One line for a key in a map.
    Lines,
}

/// The maps a console has, with the action of each key.
pub type Maps = BTreeMap<u8, [u16; KEYS]>;

pub struct Writer {
    pub encoding: Encoding,
    pub numeric: bool,
    pub shape: Shape,
}

/// `0-3,8`, for a set of maps in order.
pub fn ranges(maps: impl IntoIterator<Item = u8>) -> String {
    let mut runs: Vec<(u8, u8)> = Vec::new();
    for map in maps {
        match runs.last_mut() {
            Some((_, last)) if last.checked_add(1) == Some(map) => *last = map,
            _ => runs.push((map, map)),
        }
    }
    let runs = runs.iter().map(|(first, last)| match first == last {
        true => first.to_string(),
        false => format!("{first}-{last}"),
    });
    runs.collect::<Vec<_>>().join(",")
}

fn modifiers(map: u8) -> String {
    let set = MODIFIERS.iter().filter(|m| u16::from(map) & m.1 != 0);
    set.map(|m| format!("{}\t", m.0)).collect()
}

/// Whether an action types a letter that Caps Lock leaves as it is. One symbol
/// alone on a line is a letter that Caps Lock acts on, so this one needs a line
/// that names the map.
fn is_plain_letter(code: u16) -> bool {
    code < LETTER && latin_letter(code).is_some()
}

impl Writer {
    fn symbol(&self, code: u16) -> String {
        match self.numeric {
            true => Encoding::numeral(code),
            false => self.encoding.symbol(code),
        }
    }

    fn one(&self, out: &mut impl Write, map: u8, key: usize, code: u16) -> io::Result<()> {
        let symbol = self.symbol(code);
        let start = match map {
            0 => "plain\t".to_owned(),
            _ => format!("\t{}", modifiers(map)),
        };
        writeln!(out, "{start}keycode {key:3} = {symbol:<16}")
    }

    fn row(&self, out: &mut impl Write, key: usize, codes: &[u16]) -> io::Result<()> {
        write!(out, "keycode {key:3} =")?;
        for code in codes {
            write!(out, " {:<16}", self.symbol(*code))?;
        }
        writeln!(out)
    }

    pub fn keys(&self, out: &mut impl Write, maps: &Maps) -> io::Result<()> {
        writeln!(out, "keymaps {}", ranges(maps.keys().copied()))?;
        let alt_is_meta = self.shape == Shape::Short && alt_is_meta(maps);
        if alt_is_meta {
            writeln!(out, "alt_is_meta")?;
        }
        for key in 1..KEYS {
            let codes: Vec<(u8, u16)> = maps.iter().map(|(&map, keys)| (map, keys[key])).collect();
            match self.shape {
                Shape::Short => self.short(out, key, &codes, alt_is_meta)?,
                Shape::Columns => match codes[..] {
                    [(map, code)] if is_plain_letter(code) => self.one(out, map, key, code)?,
                    _ => {
                        let codes: Vec<_> = codes.iter().map(|c| c.1).collect();
                        self.row(out, key, &codes)?;
                    }
                },
                Shape::Lines => {
                    if codes.iter().all(|c| c.1 == HOLE) {
                        continue;
                    }
                    for (map, code) in codes {
                        self.one(out, map, key, code)?;
                    }
                    writeln!(out)?;
                }
            }
        }
        Ok(())
    }

    /// The shortest lines for a key: one symbol where that reads back as every
    /// map's action, one symbol and the maps that differ, or a column for each
    /// map up to the first without an action and then the others.
    fn short(
        &self,
        out: &mut impl Write,
        key: usize,
        codes: &[(u8, u16)],
        alt_is_meta: bool,
    ) -> io::Result<()> {
        if codes.iter().all(|c| c.1 == HOLE) {
            return Ok(());
        }
        // `alt_is_meta` says these, so the lines do not.
        let said = |map: u8| {
            let plain = codes.iter().find(|c| c.0 == map & !ALT);
            alt_is_meta && map & ALT != 0 && plain.is_some_and(|c| meta(c.1).is_some())
        };
        let mut row = [HOLE; KEYS];
        for &(map, code) in codes.iter().filter(|c| !(alt_is_meta && c.0 & ALT != 0)) {
            row[usize::from(map)] = code;
        }
        let row = &row[..=codes.last().map_or(0, |c| c.0.into())];
        let first = row[0];
        let same = row[1..].iter().filter(|c| **c == first).count();
        let empty = row.iter().filter(|c| **c == HOLE).count();
        // A letter alone says what the modifiers do with it too.
        if let Some(letter) = latin_letter(first) {
            let follows = |c: &(u8, u16)| said(c.0) || c.1 == expanded(first, c.0);
            if codes.iter().all(follows) {
                return self.row(out, key, &[letter.into()]);
            }
        }
        let alone = same > 0 && same >= empty;
        let columns = match alone {
            true => 1,
            false => row.iter().position(|c| *c == HOLE).unwrap_or(row.len()),
        };
        if columns == 1 && is_plain_letter(first) {
            let mut lines = codes.iter();
            return lines.try_for_each(|c| self.one(out, c.0, key, c.1));
        }
        self.row(out, key, &row[..columns])?;
        for &(map, code) in codes {
            // After several columns, the maps without one have no action, which
            // `alt_is_meta` does not change.
            if said(map) && (columns == 1 || usize::from(map & !ALT) < columns) {
                continue;
            }
            // One symbol stands for every map, and each of more for its own.
            let read_back = match columns {
                1 => expanded(first, map),
                _ if usize::from(map) < columns => code,
                _ => HOLE,
            };
            let differs = match alone {
                true => code != first,
                false => usize::from(map) >= columns && code != HOLE,
            };
            if differs || code != read_back {
                self.one(out, map, key, code)?;
            }
        }
        Ok(())
    }

    pub fn strings(&self, out: &mut impl Write, strings: &BTreeMap<u8, Vec<u8>>) -> io::Result<()> {
        for (&function, text) in strings {
            if text.is_empty() {
                continue;
            }
            let name = Encoding::default().symbol(crate::symbols::FUNCTION | u16::from(function));
            write!(out, "string {name} = \"")?;
            for &byte in text {
                match byte {
                    b'"' | b'\\' => write!(out, "\\{}", byte as char)?,
                    b' '..=b'~' => out.write_all(&[byte])?,
                    _ => write!(out, "\\{byte:03o}")?,
                }
            }
            writeln!(out, "\"")?;
        }
        Ok(())
    }

    pub fn compose(&self, out: &mut impl Write, table: &[[u32; 3]]) -> io::Result<()> {
        for &[accent, base, result] in table {
            out.write_all(b"compose ")?;
            for character in [accent, base] {
                match u8::try_from(character) {
                    Ok(b @ (b'\'' | b'\\')) => write!(out, "'\\{}' ", b as char)?,
                    Ok(b @ b' '..=b'~') => write!(out, "'{}' ", b as char)?,
                    Ok(b) if !self.encoding.unicode => write!(out, "'\\{b:03o}' ")?,
                    _ => write!(out, "U+{character:04x} ")?,
                }
            }
            let code = match self.encoding.unicode {
                true if character_code(result) => result as u16 ^ crate::symbols::UNICODE,
                _ => result as u16,
            };
            writeln!(out, "to {}", self.encoding.symbol(code))?;
        }
        Ok(())
    }
}

fn character_code(character: u32) -> bool {
    (0x80..0xf000).contains(&character)
}

/// Whether every key does under Alt what Meta does with the same key.
fn alt_is_meta(maps: &Maps) -> bool {
    let with_alt = |map: &u8| maps.get(&(map | ALT));
    maps.iter()
        .filter(|(map, _)| **map & ALT == 0)
        .filter_map(|(map, keys)| Some((keys, with_alt(map)?)))
        .all(|(plain, alt)| {
            let keys = plain.iter().zip(alt).skip(1);
            keys.into_iter()
                .all(|(code, alt)| meta(*code).is_none_or(|code| code == *alt))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::Reader;

    // Each of the keys is one that a short line would give another action in
    // some map, so that it needs lines of its own.
    #[test]
    fn every_shape_reads_back_to_the_same_table() {
        let mut maps = Maps::new();
        for map in [0, 1, 4, 8, 9] {
            maps.insert(map, [HOLE; KEYS]);
        }
        let mut set = |key: usize, codes: [u16; 5]| {
            for (keys, code) in maps.values_mut().zip(codes) {
                keys[key] = code;
            }
        };
        set(2, [0x31; 5]);
        set(16, [0x0b71, 0x0b51, 0x11, 0x0871, 0x0851]);
        set(17, [0x0b77, 0x0b57, 0x17, HOLE, 0x0857]);
        set(18, [0x65, 0x45, 0x05, 0x0865, 0x0845]);
        set(30, [HOLE, 0x41, HOLE, HOLE, HOLE]);
        set(59, [0x0100, 0x010a, 0x0114, 0x0500, 0x0100]);
        for shape in [Shape::Short, Shape::Columns, Shape::Lines] {
            for numeric in [false, true] {
                let writer = Writer {
                    encoding: Encoding::default(),
                    numeric,
                    shape,
                };
                let mut text = Vec::new();
                writer.keys(&mut text, &maps).unwrap();
                let mut reader = Reader::new(false, &|_| {});
                assert!(reader.read(&text, None).is_ok());
                let read = reader.finish();
                for (&map, keys) in &maps {
                    for (key, &code) in (0..=255).zip(keys).skip(1) {
                        let read = read.keys.get(&(map, key)).copied().unwrap_or(HOLE);
                        assert_eq!(read, code, "{} in map {map}", key);
                    }
                }
            }
        }
    }
}
