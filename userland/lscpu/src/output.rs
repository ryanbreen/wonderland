//! The summary's lines, and values as text. The layout is that of
//! util-linux 2.41.5's lscpu, observed as a black box on made-up sysfs trees.
use bu_table::{Column, Format, Table, Tree};
use std::io::{self, Write};

/// The summary's lines. In the flat form a line under a heading carries the
/// heading's words, and the heading is left out.
pub struct Summary {
    lines: Vec<Line>,
    nested: bool,
}

struct Line {
    depth: usize,
    label: String,
    value: Vec<u8>,
}

impl Summary {
    pub fn new(nested: bool) -> Self {
        Self {
            lines: vec![],
            nested,
        }
    }

    pub fn add(&mut self, depth: usize, label: impl Into<String>, value: impl Into<Vec<u8>>) {
        self.lines.push(Line {
            depth,
            label: label.into() + ":",
            value: value.into(),
        });
    }

    pub fn heading(&mut self, label: &str) {
        if self.nested {
            self.add(0, label, "");
        }
    }

    /// Print it as aligned lines. A value too long for `columns` goes on
    /// below itself.
    pub fn print(&self, out: &mut dyn Write, columns: Option<usize>) -> io::Result<()> {
        let indent = |line: &Line| if self.nested { 2 * line.depth } else { 0 };
        let width = self
            .lines
            .iter()
            .map(|line| indent(line) + line.label.len())
            .max()
            .unwrap_or(0)
            + 1;
        let room = columns
            .and_then(|columns| columns.checked_sub(width))
            .filter(|&room| room > 0);
        for line in &self.lines {
            let label = format!("{:1$}{2}", "", indent(line), line.label);
            write!(out, "{label:width$}")?;
            let value = String::from_utf8_lossy(&line.value);
            for (n, c) in value.chars().enumerate() {
                if n > 0 && room.is_some_and(|room| n % room == 0) {
                    write!(out, "\n{:width$}", "")?;
                }
                write!(out, "{}", if c.is_control() { '?' } else { c })?;
            }
            writeln!(out)?;
        }
        Ok(())
    }

    pub fn json(self, out: &mut dyn Write) -> io::Result<()> {
        let mut parents = Vec::new();
        let mut above = Vec::new();
        for (n, line) in self.lines.iter().enumerate() {
            above.truncate(line.depth);
            parents.push(above.last().copied().filter(|_| self.nested));
            above.push(n);
        }
        let table = Table {
            name: "lscpu",
            columns: vec![Column::text("FIELD"), Column::text("DATA")],
            rows: self
                .lines
                .into_iter()
                .map(|line| vec![line.label.into(), line.value])
                .collect(),
            tree: Some(Tree {
                column: 0,
                parents,
                ascii: true,
                ..Tree::default()
            }),
            ..Table::default()
        };
        table.print(out, Format::Json, false)
    }
}

/// Processors as a list, in which three or more in a row make a range.
pub fn list(cpus: &[usize]) -> String {
    let mut words = Vec::new();
    for run in cpus.chunk_by(|a, b| a + 1 == *b) {
        match run {
            [first, _, .., last] => words.push(format!("{first}-{last}")),
            _ => words.extend(run.iter().map(usize::to_string)),
        }
    }
    words.join(",")
}

/// Processors as a mask in hexadecimal.
pub fn mask(cpus: &[usize]) -> String {
    let mut digits = vec![0u32; cpus.iter().max().map_or(1, |last| last / 4 + 1)];
    for cpu in cpus {
        digits[cpu / 4] |= 1 << (cpu % 4);
    }
    digits
        .iter()
        .rev()
        .filter_map(|&digit| char::from_digit(digit, 16))
        .collect()
}

/// A size in the largest unit of 1024 that it reaches, with one decimal when
/// the fraction rounds to one: `7.5M`, or `7.5 MiB` in the long form.
pub fn size(bytes: u64, plain: bool, long: bool) -> String {
    let unit = (0..5)
        .rev()
        .find(|unit| bytes >> (10 * unit) > 0)
        .unwrap_or(0);
    if plain {
        return bytes.to_string();
    }
    if unit == 0 {
        return format!("{bytes}{}", if long { " B" } else { "B" });
    }
    let shift = 10 * unit;
    let thousandths = ((bytes & ((1 << shift) - 1)) * 1000) >> shift;
    let tenths = (bytes >> shift) * 10 + (thousandths + 50) / 100;
    let number = match (tenths / 10, tenths % 10) {
        (whole, 0) => whole.to_string(),
        (whole, tenth) => format!("{whole}.{tenth}"),
    };
    let letter = b"BKMGT"[unit] as char;
    if long {
        format!("{number} {letter}iB")
    } else {
        format!("{number}{letter}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processors_read_as_ranges_and_masks() {
        assert_eq!(list(&[0, 1, 2, 5, 6, 9]), "0-2,5,6,9");
        assert_eq!((list(&[]).as_str(), mask(&[]).as_str()), ("", "0"));
        assert_eq!(mask(&[0, 1, 35]), "800000003");
    }

    #[test]
    fn sizes_round_to_tenths() {
        assert_eq!(size(7_864_320, false, true), "7.5 MiB");
        assert_eq!(size(1_310_720, false, false), "1.3M");
        assert_eq!(size((1 << 20) - 1, false, false), "1024K");
        assert_eq!(size(98_304, true, true), "98304");
    }

    #[test]
    fn a_long_value_goes_on_below_itself() {
        let mut summary = Summary::new(true);
        summary.add(0, "Vendor", "v");
        summary.add(1, "Flags", "abcdefg");
        let mut out = Vec::new();
        summary.print(&mut out, Some(12)).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Vendor:  v\n  Flags: abc\n         def\n         g\n"
        );
    }
}
