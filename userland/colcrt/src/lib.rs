//! Place glyphs on half-line rows. Odd rows hold the lines of text, and the
//! even ones between them hold underlines and half-line motions.
#![forbid(unsafe_code)]
use bu_bytes::ByteSlice;
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    process::ExitCode,
};

/// Text beyond this column is left out.
const COLUMNS: usize = 132;

#[derive(Clone, Default)]
struct Row {
    cells: Vec<Vec<u8>>,
    /// The line of this row had a character, even a blank. An underline counts for
    /// the row it is put on.
    seen: bool,
}

struct Page {
    rows: Vec<Row>,
    /// The number of the first row still held.
    base: usize,
    all: bool,
    hide: bool,
}

impl Page {
    fn row(&mut self, y: usize) -> &mut Row {
        if self.rows.len() <= y {
            self.rows.resize_with(y + 1, Row::default);
        }
        &mut self.rows[y]
    }

    fn put(&mut self, y: usize, x: usize, glyph: &[u8]) {
        let cells = &mut self.row(y).cells;
        if cells.len() <= x {
            cells.resize(x + 1, b" ".to_vec());
        }
        match (cells[x].as_slice(), glyph) {
            (b"|", b"-") | (b"-", b"|") => cells[x] = b"+".to_vec(),
            (b" ", _) => cells[x] = glyph.to_vec(),
            _ => (),
        }
    }

    /// Write the first rows. The one numbered `open` gets no newline.
    fn emit(&mut self, count: usize, open: Option<usize>, out: &mut dyn Write) -> io::Result<()> {
        for (index, mut row) in self.rows.drain(..count).enumerate() {
            while row.cells.last().is_some_and(|c| c == b" ") {
                row.cells.pop();
            }
            let blank = if (self.base + index) % 2 == 0 {
                self.all && row.seen
            } else {
                self.all || self.hide || row.seen || self.base + index == 1
            };
            if row.cells.is_empty() && !blank {
                continue;
            }
            for glyph in row.cells {
                out.write_all(&glyph)?
            }
            if open != Some(index) {
                writeln!(out)?;
            }
        }
        self.base += count;
        Ok(())
    }
}

fn filter(mut reader: impl Read, all: bool, hide: bool, out: &mut dyn Write) -> io::Result<()> {
    let mut page = Page {
        rows: vec![],
        base: 0,
        all,
        hide,
    };
    page.row(0).seen = true;
    let (mut y, mut x) = (1usize, 0usize);
    let mut input = [0u8; 8192];
    let mut kept = 0;
    let (mut ended, mut escape, mut motion) = (true, false, false);
    loop {
        let n = reader.read(&mut input[kept..])?;
        let len = kept + n;
        let mut i = 0;
        while i < len {
            // Leave a possible partial scalar for the next read.
            if n != 0 && input[i] >= 0xc2 && len - i < 4 {
                break;
            }
            let width = input[i..len].units().next().unwrap().width();
            let glyph = &input[i..i + width];
            i += width;
            // Keep the most recent page available for reverse line feeds.
            if y >= 256 {
                // Motions alone come this far without a row.
                page.row(y);
                page.emit(128, None, out)?;
                y -= 128;
            }
            ended = glyph == b"\n";
            if std::mem::take(&mut escape) {
                match glyph {
                    b"7" => y = y.saturating_sub(2),
                    b"8" => y = y.saturating_sub(1),
                    b"9" => y += 1,
                    _ => (),
                }
                motion = true;
                continue;
            }
            match glyph {
                b"\n" => {
                    page.row(y);
                    y += 2;
                    x = 0;
                    continue;
                }
                // A tab at a stop stays there.
                b"\t" => {
                    x = x.next_multiple_of(8);
                    continue;
                }
                b"\x1b" => {
                    escape = true;
                    continue;
                }
                // No other control character moves or prints.
                [..=0x1f | 0x7f] | [0xc2, 0x80..=0x9f] => continue,
                _ => (),
            }
            if x >= COLUMNS {
                continue;
            }
            if y % 2 == 1 {
                page.row(y + 1).seen = true;
                page.row(y).seen |= glyph != b"_";
            }
            match glyph {
                b"_" if hide => (),
                b"_" => page.put(y + 1, x, b"-"),
                _ => page.put(y, x, glyph),
            }
            x += 1;
        }
        if n == 0 {
            break;
        }
        input.copy_within(i..len, 0);
        kept = len - i;
    }
    // A last line without a newline is on the page too. It gets none, unless
    // it reaches the last column.
    let end = if ended { y } else { y + 2 };
    while page.rows.len() > end && page.rows.last().is_some_and(|r| r.cells.is_empty()) {
        page.rows.pop();
    }
    if page.rows.len() < end {
        page.row(end - 1);
    }
    let open = (!ended && !motion && x < COLUMNS).then_some(y);
    page.emit(page.rows.len(), open, out)
}
fn run(argv: impl Iterator<Item = OsString>) -> io::Result<()> {
    bu_sys::quiet_sigpipe();
    let (mut all, mut hide, mut operands) = (false, false, false);
    let mut files = vec![];
    for a in argv.skip(1) {
        if !operands {
            match a.as_encoded_bytes() {
                b"-2" | b"--half-lines" => {
                    all = true;
                    continue;
                }
                b"-" | b"--no-underlining" => {
                    hide = true;
                    continue;
                }
                b"-h" | b"--help" => return help(),
                b"-V" | b"--version" => return version(),
                b"--" => {
                    operands = true;
                    continue;
                }
                [b'-', b'-', ..] => {
                    return Err(usage(&[
                        b"unrecognized option '",
                        a.as_encoded_bytes(),
                        b"'",
                    ]))
                }
                [b'-', flags @ ..] => {
                    // Grouped short options, as getopt reads them.
                    if let Some(&bad) = flags.iter().find(|f| !b"2hV".contains(f)) {
                        return Err(usage(&[b"invalid option -- '", &[bad], b"'"]));
                    }
                    for flag in flags {
                        match flag {
                            b'2' => all = true,
                            b'h' => return help(),
                            _ => return version(),
                        }
                    }
                    continue;
                }
                _ => (),
            }
        }
        files.push(a)
    }
    let mut out = bu_sys::stdout();
    if files.is_empty() {
        filter(io::stdin().lock(), all, hide, &mut out)?
    }
    for file in files {
        let input = std::fs::File::open(&file).map_err(|e| {
            Failure(
                [
                    b"cannot open ",
                    file.as_encoded_bytes(),
                    b": ",
                    bu_diag::file_error(&e).as_bytes(),
                ]
                .concat(),
            )
        });
        filter(input.map_err(io::Error::other)?, all, hide, &mut out)?
    }
    out.flush()
}
fn help() -> io::Result<()> {
    writeln!(
        bu_sys::stdout(),
        "Usage: colcrt [-2] [-] [file ...]
Show half-line text on separate rows. Use - to omit underlining and -2 to retain empty rows."
    )
}
fn version() -> io::Result<()> {
    writeln!(
        bu_sys::stdout(),
        "{}",
        bu_diag::version_line("colcrt", env!("CARGO_PKG_VERSION"))
    )
}
/// A diagnostic in the operand's own bytes, which need not be UTF-8.
#[derive(Debug)]
struct Failure(Vec<u8>);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.diagnostic())
    }
}
impl std::error::Error for Failure {}
fn usage(pieces: &[&[u8]]) -> io::Error {
    let mut text = pieces.concat();
    text.extend_from_slice(b"\nTry 'colcrt --help' for more information.");
    io::Error::other(Failure(text))
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    if let Err(e) = run(argv) {
        let mut err = io::stderr().lock();
        let _ = err.write_all(b"colcrt: ");
        let _ = match e
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Failure>())
        {
            Some(Failure(bytes)) => err.write_all(bytes),
            None => write!(err, "{}", bu_diag::file_error(&e)),
        };
        let _ = err.write_all(b"\n");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// As colcrt of util-linux 2.41.5 ends the last line of a file without a newline.
#[test]
fn a_last_line_that_is_full_gets_a_newline() {
    let last = |text: &str| {
        let mut out = Vec::new();
        filter(text.as_bytes(), false, false, &mut out).unwrap();
        out.ends_with(b"\n")
    };
    let full = "x".repeat(COLUMNS);
    assert!(!last(&full[1..]));
    assert!(!last(&format!("{full}y\nabc")));
    for more in ["", "y", " ", "\t", "\r"] {
        assert!(last(&format!("{full}{more}")), "{more:?}");
    }
    assert!(last(&format!("{}\t", &full[1..])));
}

#[test]
fn motions_alone_go_down_any_number_of_rows() {
    let page = |half_lines, all| {
        let input = [b"\x1b9".repeat(half_lines), b"x\n".to_vec()].concat();
        let mut out = Vec::new();
        filter(input.as_slice(), all, false, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    // Rows are written out from the 256th on.
    for half_lines in [254, 256, 1000] {
        assert_eq!(page(half_lines, false), "\nx\n", "{half_lines}");
        let rows = page(half_lines, true);
        assert_eq!(rows.lines().count(), page(4, true).lines().count() + half_lines / 2 - 2);
        assert!(rows.trim_start_matches('\n').starts_with("x\n"));
    }
}
