//! col(1) — reorder lines after reverse cursor motion.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::process::ExitCode;
const HELP: &str = r#"Usage: col [OPTION]...
Read standard input and write rows in forward order, preserving overstrikes.
  -b, --no-backspaces  Keep only the last glyph at each position.
  -x, --spaces  Fill gaps with spaces.
  -h, --tabs  Use tabs where possible.
  -f, --fine  Retain half-line positions.
  -l, --lines N  Buffer at least N lines for reverse motion.
  -p, --pass  Preserve unrecognized control sequences.
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("no-backspaces", Some('b'), Arg::Flag),
    Spec::new("spaces", Some('x'), Arg::Flag),
    Spec::new("tabs", Some('h'), Arg::Flag),
    Spec::new("fine", Some('f'), Arg::Flag),
    Spec::new("lines", Some('l'), Arg::Required),
    Spec::new("pass", Some('p'), Arg::Flag),
    Spec::new("help", Some('H'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("col");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }

    let mut page = Page::default();
    let mut fine = false;
    let mut pass = false;
    let mut limit = 256;
    for o in parsed.options {
        match o.name {
            "no-backspaces" => page.last = true,
            "fine" => fine = true,
            "tabs" => page.spaces = false,
            "spaces" => page.spaces = true,
            "pass" => pass = true,
            "lines" => {
                let value = o.value.unwrap();
                let Some(n) = value
                    .to_str()
                    .and_then(|s| s.parse::<i32>().ok())
                    .filter(|n| *n > 0)
                else {
                    // The value keeps its bytes, as the reference prints them.
                    use std::os::unix::ffi::OsStrExt;
                    let mut err = std::io::stderr().lock();
                    let _ = err
                        .write_all(b"col: bad -l argument: '")
                        .and_then(|_| err.write_all(value.as_bytes()))
                        .and_then(|_| err.write_all(b"'\n"));
                    return ExitCode::FAILURE;
                };
                limit = i64::from(n) * 2;
            }
            _ => {}
        }
    }
    if !parsed.operands.is_empty() {
        return diag.usage("bad usage", 1);
    }
    diag.finish(
        bu_diag::stdout(|out| {
            let mut input = bu_io::stdin()?;
            let mut data = Vec::new();
            let (mut y, mut x, mut top) = (0i64, 0usize, 0i64);
            let mut alt = false;
            let ascii = bu_table::ascii_only();
            while input.read_until(b'\n', &mut data)? != 0 {
                let row = if fine { y } else { y + (y & 1) };
                show_bytes(&mut data, ascii);
                let text = data.strip_suffix(b"\n").unwrap_or(&data);
                if x == 0 && !alt && !page.rows.contains_key(&row) && is_plain(text) {
                    if text.iter().any(|b| !matches!(b, b' ' | b'\t')) {
                        page.rows.entry(row).or_default().text = text.to_vec();
                    }
                    if text.len() < data.len() {
                        y += 2;
                        top = top.max(y);
                    } else {
                        // Nothing comes behind a line without an end.
                        break;
                    }
                } else {
                    let mut units = data.unit_indices();
                    while let Some((i, u)) = units.next() {
                        let mut bytes = &data[i..i + u.width()];
                        match u.scalar() {
                            Some('\n') => {
                                y += 2;
                                x = 0;
                            }
                            Some('\r') => x = 0,
                            Some('\x0b') => y -= 2,
                            Some('\t') => x += 8 - x % 8,
                            Some(' ') => x += 1,
                            Some('\x08') => x = x.saturating_sub(1),
                            Some('\x0e') => alt = true,
                            Some('\x0f') => alt = false,
                            c => {
                                if c == Some('\x1b') {
                                    let Some((j, next)) = units.next() else { break };
                                    match next.scalar() {
                                        Some('\x07') => {
                                            y -= 2;
                                            continue;
                                        }
                                        Some('\x08') => {
                                            y -= 1;
                                            continue;
                                        }
                                        Some('\t') => {
                                            y += 1;
                                            continue;
                                        }
                                        _ if pass => bytes = &data[i..j + next.width()],
                                        _ => continue,
                                    }
                                } else if !pass && c.is_some_and(char::is_control) {
                                    continue;
                                }
                                let row = if fine { y } else { y + (y & 1) };
                                let width = bu_screen::columns(bytes);
                                let last = page.last;
                                let line = page.rows.entry(row).or_default().cells(last);
                                if width == 0 {
                                    if let Some((_, prev)) = line.range_mut(..=x).next_back() {
                                        prev.bytes.extend_from_slice(bytes);
                                        continue;
                                    }
                                }
                                let cell = line.entry(x).or_default();
                                if last {
                                    cell.bytes.clear();
                                } else if !cell.bytes.is_empty() {
                                    cell.bytes.extend(std::iter::repeat_n(8, cell.width));
                                }
                                if cell.alt != alt {
                                    cell.bytes.push(if alt { 14 } else { 15 });
                                    cell.alt = alt;
                                }
                                cell.bytes.extend_from_slice(bytes);
                                cell.width = width;
                                x += width;
                            }
                        }
                        top = top.max(y);
                    }
                }
                data.clear();
                page.flush(out, top - limit)?;
            }
            page.flush(out, i64::MAX)?;
            let end = top.max(page.y.unwrap_or(0) + if page.y.is_some() { 1 } else { 0 });
            page.advance(out, end + (end & 1), false)
        }),
        0,
    )
}
/// Write each byte that is not text as \xHH. In the C locale only ASCII is text.
fn show_bytes(line: &mut Vec<u8>, ascii: bool) {
    if line.is_ascii() || !ascii && std::str::from_utf8(line).is_ok() {
        return;
    }
    let mut shown = Vec::with_capacity(line.len() * 2);
    for chunk in line.utf8_chunks() {
        let (text, rest) = match ascii {
            true => (&b""[..], [chunk.valid().as_bytes(), chunk.invalid()].concat()),
            false => (chunk.valid().as_bytes(), chunk.invalid().to_vec()),
        };
        shown.extend_from_slice(text);
        for byte in rest {
            match byte.is_ascii() {
                true => shown.push(byte),
                false => shown.extend_from_slice(format!("\\x{byte:02x}").as_bytes()),
            }
        }
    }
    *line = shown;
}
use bu_bytes::ByteSlice;
use std::{
    collections::BTreeMap,
    io::{self, Write},
    ops::Range,
};
#[derive(Default)]
struct Cell {
    bytes: Vec<u8>,
    width: usize,
    alt: bool,
}
/// A line that came in order is kept as it was read. Its characters get cells of their own
/// once something else lands on them.
#[derive(Default)]
struct Row {
    text: Vec<u8>,
    cells: BTreeMap<usize, Cell>,
}
impl Row {
    fn cells(&mut self, last: bool) -> &mut BTreeMap<usize, Cell> {
        let text = std::mem::take(&mut self.text);
        self.cells.extend(glyphs(&text, last).map(|(at, bytes, width)| {
            let (bytes, alt) = (text[bytes].to_vec(), false);
            (at, Cell { bytes, width, alt })
        }));
        &mut self.cells
    }
}

/// Whether the line is only blanks and characters that each take up room. Between two of one
/// column there can be a backspace, which puts the second on the first.
fn is_plain(line: &[u8]) -> bool {
    // The width of a character, or 0 where a backspace cannot stand.
    let (mut before, mut struck) = (0, false);
    let plain = line.unit_indices().all(|(i, u)| {
        let width = match u.scalar() {
            Some('\t' | ' ') => 0,
            Some('!'..='~') => 1,
            Some('\x08') if before == 1 && !struck => {
                struck = true;
                return true;
            }
            Some(c) if !c.is_control() => match bu_screen::columns(&line[i..i + u.width()]) {
                0 => return false,
                width => width,
            },
            _ => return false,
        };
        before = width;
        !std::mem::take(&mut struck) || width == 1
    });
    plain && !struck
}

/// Where each character of a plain line is, on paper and in the line, and how wide it is. Those
/// that are struck over one another count as one, or with `last` only the last of them does.
fn glyphs(line: &[u8], last: bool) -> impl Iterator<Item = (usize, Range<usize>, usize)> + '_ {
    let mut x = 0;
    let mut units = line.unit_indices();
    std::iter::from_fn(move || loop {
        let (i, u) = units.next()?;
        let mut bytes = i..i + u.width();
        let width = match u.scalar() {
            Some('\t') => 8 - x % 8,
            Some(' '..='~') => 1,
            _ => bu_screen::columns(&line[bytes.clone()]),
        };
        while line.get(bytes.end) == Some(&8) {
            let struck = units.nth(1).map_or(0, |(_, u)| u.width());
            let start = if last { bytes.end + 1 } else { bytes.start };
            bytes = start..bytes.end + 1 + struck;
        }
        let at = x;
        x += width;
        if !matches!(line[i], b' ' | b'\t') {
            return Some((at, bytes, width));
        }
    })
}

#[derive(Default)]
struct Page {
    rows: BTreeMap<i64, Row>,
    spaces: bool,
    /// Whether each place keeps only what was struck last.
    last: bool,
    y: Option<i64>,
}
impl Page {
    fn advance(&mut self, out: &mut impl Write, row: i64, printing: bool) -> io::Result<()> {
        let distance = row - self.y.unwrap_or(row.min(0));
        if distance > 0 {
            bu_io::pad(out, b'\n', (distance / 2) as usize)?;
            if distance % 2 == 1 {
                out.write_all(b"\x1b9")?;
                if printing {
                    out.write_all(b"\r")?;
                }
            }
        }
        self.y = Some(row);
        Ok(())
    }
    /// Go from one column to another.
    fn fill(&self, out: &mut impl Write, mut column: usize, at: usize) -> io::Result<()> {
        while !self.spaces && at - column > 1 && column / 8 < at / 8 {
            out.write_all(b"\t")?;
            column += 8 - column % 8;
        }
        bu_io::pad(out, b' ', at - column)
    }
    fn flush(&mut self, out: &mut impl Write, before: i64) -> io::Result<()> {
        while self
            .rows
            .first_key_value()
            .is_some_and(|(&y, _)| y < before)
        {
            let (y, line) = self.rows.pop_first().unwrap();
            self.advance(out, y, true)?;
            let (mut column, mut word) = (0, 0..0);
            for (at, bytes, width) in glyphs(&line.text, self.last) {
                if at > column || bytes.start != word.end {
                    out.write_all(&line.text[word])?;
                    self.fill(out, column, at)?;
                    word = bytes.start..bytes.start;
                }
                word.end = bytes.end;
                column = at + width;
            }
            out.write_all(&line.text[word])?;
            for (at, cell) in line.cells {
                if at < column {
                    continue;
                }
                self.fill(out, column, at)?;
                out.write_all(&cell.bytes)?;
                if cell.alt {
                    out.write_all(&[15])?;
                }
                column = at + cell.width;
            }
        }
        Ok(())
    }
}
