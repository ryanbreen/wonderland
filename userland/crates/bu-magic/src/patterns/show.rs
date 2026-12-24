//! Print patterns, for -c and -l.
use super::{Amount, Entry, Kind, Line, Patterns, Value};
use std::io::{self, Write};

impl Patterns {
    /// Every line as it was understood.
    pub fn check(&self, out: &mut dyn Write) -> io::Result<()> {
        let mut entries: Vec<_> = self.entries.iter().chain(&self.named).collect();
        entries.sort_by_key(|entry| (entry.file, entry.lines[0].number));
        for entry in entries {
            for line in &entry.lines {
                out.write_all(&self.files[entry.file])?;
                writeln!(out, ", {}: {}", line.number, line.show())?;
            }
        }
        Ok(())
    }

    /// The patterns in the order they are tried.
    pub fn list(&self, set: usize, out: &mut dyn Write) -> io::Result<()> {
        writeln!(out, "Set {set}:")?;
        for (title, text) in [("Binary", false), ("Text", true)] {
            writeln!(out, "{title} patterns:")?;
            for entry in self.tried(text) {
                entry.list(out)?;
            }
        }
        Ok(())
    }
}

impl Entry {
    fn list(&self, out: &mut dyn Write) -> io::Result<()> {
        // The first line that says something speaks for the pattern.
        let says = |line: &&Line| !line.message.is_empty();
        let speaker = self.lines.iter().find(says).unwrap_or(&self.lines[0]);
        write!(
            out,
            "Strength = {:3}@{}: ",
            self.strength, self.lines[0].number
        )?;
        out.write_all(&speaker.message)?;
        out.write_all(b" [")?;
        let mime = self.lines.iter().find(|line| !line.mime.is_empty());
        out.write_all(mime.map_or(b"", |line| &line.mime[..]))?;
        out.write_all(b"]\n")
    }
}

impl Line {
    pub(super) fn show(&self) -> String {
        let mut out = ">".repeat(self.level + 1) + " ";
        let place = &self.place;
        if place.relative {
            out.push('&');
        }
        match &place.pointer {
            None if place.from_end => out += &format!("-{}", place.offset.unsigned_abs()),
            None => out += &place.offset.to_string(),
            Some(pointer) => {
                let relative = if pointer.relative { "&" } else { "" };
                let kind = match pointer.letter {
                    b'b' | b'c' | b'B' | b'C' => "byte",
                    b'h' | b's' => "leshort",
                    b'H' | b'S' => "beshort",
                    b'i' => "leid3",
                    b'I' => "beid3",
                    b'l' => "lelong",
                    b'L' => "belong",
                    b'm' => "melong",
                    b'q' => "lequad",
                    b'Q' => "bequad",
                    b'o' => "octal",
                    b'e' | b'f' | b'g' => "ledouble",
                    _ => "bedouble",
                };
                let change = match pointer.change {
                    Some((operator, Amount::Number(n))) => format!("{}{n}", operator as char),
                    Some((operator, Amount::At(n))) => format!("{}({n})", operator as char),
                    None => "&0".to_owned(),
                };
                out += &format!("{relative}{}({kind},{change}),", place.offset);
            }
        }
        out += &format!(" {}", self.type_name);
        self.modifiers(&mut out);
        out.push(',');
        if self.operator == b'x' {
            out.push('x');
        } else {
            out.push(self.operator as char);
            match &self.value {
                Value::None => {}
                Value::Number(n) if matches!(self.kind, Kind::Date(..)) => {
                    let Kind::Date(_, _, clock) = self.kind else {
                        unreachable!()
                    };
                    out += &super::run::date(*n, clock)
                }
                Value::Number(n) if matches!(self.kind, Kind::DosDate(_)) => {
                    out += &super::run::dos_date(*n)
                }
                Value::Number(n) if matches!(self.kind, Kind::DosTime(_)) => {
                    out += &super::run::dos_time(*n)
                }
                Value::Number(n) if self.unsigned => out += &n.to_string(),
                Value::Number(n) => out += &(*n as i64).to_string(),
                Value::Float(n) => out += &n.to_string(),
                Value::Bytes(bytes) if matches!(self.kind, Kind::Name | Kind::Use) => {
                    out += &format!("'{}'", escaped(bytes))
                }
                Value::Bytes(bytes) => out += &escaped(bytes),
            }
        }
        let joined = if self.joined { "\\b" } else { "" };
        let message = String::from_utf8_lossy(&self.message);
        out + &format!(",\"{joined}{message}\"]")
    }

    fn modifiers(&self, out: &mut String) {
        if self.kind.is_text() {
            let flags = self.flags;
            let letters = [
                (flags.compact, 'W'),
                (flags.optional, 'w'),
                (flags.lower, 'c'),
                (flags.upper, 'C'),
                (flags.start, 's'),
                (flags.text, 't'),
                (flags.binary, 'b'),
                (flags.lines, 'l'),
                (flags.trim, 'T'),
                (flags.word, 'f'),
            ];
            let set: String = letters.iter().filter(|l| l.0).map(|l| l.1).collect();
            if !set.is_empty() {
                *out += &format!("/{set}");
            }
            if self.range != 0 {
                *out += &format!("/{}", self.range);
            }
        } else if !matches!(self.kind, Kind::Name | Kind::Use | Kind::Indirect) {
            match self.mask {
                Some((operator, mask)) => {
                    let width = self.kind.width().unwrap_or(8);
                    let mask = super::run::extend(mask, width, self.unsigned);
                    *out += &format!("{}{mask:08x}", operator as char)
                }
                None => out.push('&'),
            }
        }
    }
}

/// With the escapes that a pattern file reads back.
fn escaped(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            7 => out.push_str("\\a"),
            8 => out.push_str("\\b"),
            9 => out.push_str("\\t"),
            10 => out.push_str("\\n"),
            11 => out.push_str("\\v"),
            12 => out.push_str("\\f"),
            13 => out.push_str("\\r"),
            b' '..=b'~' => out.push(b.into()),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out
}
