use crate::options::{Binary, Name, Options};
use bu_bytes::Charset;
use bu_messages::{raw, tr};
use std::{
    collections::HashMap,
    io::{self, Write},
    ops::Range,
    os::unix::ffi::OsStrExt,
};

pub struct Row {
    pub bytes: Vec<u8>,
    pub line: usize,
    pub offset: u64,
    pub hits: Vec<Range<usize>>,
}

#[derive(Default)]
pub struct Palette {
    codes: HashMap<String, String>,
    erase: bool,
    reverse: bool,
}
impl Palette {
    pub fn new(enabled: bool) -> Self {
        let mut p = Self::default();
        if enabled {
            p.erase = true;
            let colors = std::env::var_os("GREP_COLORS").unwrap_or_default();
            let legacy = std::env::var_os("GREP_COLOR");
            let old = legacy
                .as_ref()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b == b';' || b.is_ascii_digit()))
                .map(|s| format!("mt={s}"));
            if let Some(mt) = &old {
                if colors.is_empty() {
                    // Digits and semicolons.
                    let colors = raw(&mt[3..]);
                    let old = tr!("warning: GREP_COLOR='%s' is deprecated; use GREP_COLORS='mt=%s'", colors, colors);
                    bu_messages::text!("grep: %s", old).tell_line();
                }
            }
            for item in "mt=01;31:fn=35:ln=32:bn=32:se=36"
                .split(':')
                .chain(old.as_deref())
                .chain(
                    colors
                        .as_bytes()
                        .split(|&b| b == b':')
                        .filter_map(|s| std::str::from_utf8(s).ok()),
                )
            {
                match item {
                    "ne" => p.erase = false,
                    "rv" => p.reverse = true,
                    _ => {
                        if let Some((key, code)) = item.split_once('=') {
                            if code.bytes().all(|b| b == b';' || b.is_ascii_digit()) {
                                if key == "mt" {
                                    p.codes.insert("ms".into(), code.into());
                                    p.codes.insert("mc".into(), code.into());
                                } else {
                                    p.codes.insert(key.into(), code.into());
                                }
                            }
                        }
                    }
                }
            }
        }
        p
    }

    fn code(&self, kind: &str) -> Option<&String> {
        self.codes.get(kind).filter(|code| !code.is_empty())
    }
    fn erase(&self) -> &'static str {
        if self.erase {
            "\x1b[K"
        } else {
            ""
        }
    }
    fn start(&self, out: &mut impl Write, kind: &str) -> io::Result<()> {
        match self.code(kind) {
            Some(code) => write!(out, "\x1b[{code}m{}", self.erase()),
            None => Ok(()),
        }
    }

    pub fn paint(&self, out: &mut impl Write, kind: &str, data: &[u8]) -> io::Result<()> {
        if data.is_empty() || self.code(kind).is_none() {
            return out.write_all(data);
        }
        self.start(out, kind)?;
        out.write_all(data)?;
        write!(out, "\x1b[m{}", self.erase())
    }
}

pub struct Output<'a, W> {
    pub out: &'a mut W,
    pub opts: &'a Options,
    pub palette: &'a Palette,
    pub name: Name<'a>,
    pub show: bool,
    pub width: usize,
    pub suppressed: bool,
    /// Whether to stop at the first match of a file.
    pub first: bool,
    pub previous: usize,
    pub printed: &'a mut bool,
    /// What `line` writes before each line of the file: the name and what ends it. It is empty
    /// before the first one.
    pub head: Vec<u8>,
}

/// Write NUMBER in decimal, and then END.
fn write_number(out: &mut impl Write, mut number: usize, end: u8) -> io::Result<()> {
    // A u64 has at most 20 digits.
    let mut text = [end; 21];
    let mut at = text.len() - 1;
    loop {
        at -= 1;
        text[at] = b'0' + (number % 10) as u8;
        number /= 10;
        if number == 0 {
            return out.write_all(&text[at..]);
        }
    }
}

#[test]
fn a_number_is_written_as_the_formatter_does() {
    for number in [0, 9, 10, 99, 1234567890, usize::MAX] {
        let mut out = Vec::new();
        write_number(&mut out, number, b':').unwrap();
        assert_eq!(out, format!("{number}:").into_bytes());
    }
}

impl<W: Write> Output<'_, W> {
    fn field(&mut self, key: &str, data: &[u8], sep: &[u8]) -> io::Result<()> {
        self.palette.paint(self.out, key, data)?;
        if key == "fn" && self.opts.null {
            self.out.write_all(&[0])
        } else {
            self.palette.paint(self.out, "se", sep)
        }
    }

    pub fn summary(&mut self, count: usize) -> io::Result<()> {
        let o = self.opts;
        if o.quiet {
            return Ok(());
        }
        if let Some(want) = o.list {
            if want == (count != 0) {
                self.palette.paint(self.out, "fn", self.name.as_bytes())?;
                self.out.write_all(if o.null { b"\0" } else { b"\n" })?;
            }
        } else if o.count {
            if self.show {
                self.field("fn", self.name.as_bytes(), b":")?
            }
            writeln!(self.out, "{count}")?;
        }
        Ok(())
    }

    fn prefix(&mut self, row: &Row, selected: bool, start: usize) -> io::Result<()> {
        let o = self.opts;
        let sep = if selected { b":" } else { b"-" };
        if self.show {
            self.field("fn", self.name.as_bytes(), sep)?
        }
        let width = self.width;
        if o.number {
            self.field("ln", format!("{:width$}", row.line).as_bytes(), sep)?
        }
        if o.byte {
            self.field(
                "bn",
                format!("{:width$}", row.offset + start as u64).as_bytes(),
                sep,
            )?
        }
        // An empty line has nothing to align.
        if o.tab && !row.bytes.is_empty() && (self.show || o.number || o.byte) {
            self.out.write_all(b"\t")?
        }
        Ok(())
    }
    /// A LINE with its end, in a run without colors. MARK says if it is selected.
    pub fn line(&mut self, number: usize, line: &[u8], mark: char) -> io::Result<()> {
        if self.show {
            let end = if self.opts.null { b'\0' } else { mark as u8 };
            if self.head.last() != Some(&end) {
                self.head.clear();
                self.head.extend_from_slice(self.name.as_bytes());
                self.head.push(end);
            }
            self.out.write_all(&self.head)?;
        }
        if self.opts.number {
            write_number(self.out, number, mark as u8)?;
        }
        self.out.write_all(line)
    }
    fn end(&mut self) -> io::Result<()> {
        self.out.write_all(&[self.opts.delim])?;
        if self.opts.flush {
            self.out.flush()?
        }
        Ok(())
    }

    /// What stands between lines that are not side by side.
    pub fn separate(&mut self) -> io::Result<()> {
        if let Some(s) = &self.opts.separator {
            self.palette.paint(self.out, "se", s.as_bytes())?;
            self.out.write_all(b"\n")?;
        }
        Ok(())
    }

    pub fn row(&mut self, row: &Row, selected: bool) -> io::Result<()> {
        let o = self.opts;
        // For -o only the emitted spans need to be valid text.
        let check = o.binary != Binary::Text && o.charset == Charset::Utf8;
        if o.context && *self.printed && (self.previous == 0 || self.previous + 1 < row.line) {
            self.separate()?;
        }
        *self.printed = true;
        self.previous = row.line;
        if !o.only && check && std::str::from_utf8(&row.bytes).is_err() {
            self.suppressed = true;
            return Ok(());
        }
        let kind = if selected { "ms" } else { "mc" };
        if o.only {
            // Under -v, the lines with a match are the context.
            if selected && o.invert {
                return Ok(());
            }
            for r in &row.hits {
                if check && std::str::from_utf8(&row.bytes[r.clone()]).is_err() {
                    self.suppressed = true;
                    break;
                }
                self.prefix(row, selected, r.start)?;
                self.palette.paint(self.out, kind, &row.bytes[r.clone()])?;
                self.end()?;
            }
            return Ok(());
        }
        self.prefix(row, selected, 0)?;
        let base = if selected ^ (self.palette.reverse && o.invert) {
            "sl"
        } else {
            "cx"
        };
        let mut at = 0;
        // Matches without a color of their own do not interrupt the line's.
        let marked = self.palette.code(kind).is_some();
        for r in row.hits.iter().filter(|r| marked && !r.is_empty()) {
            // The color of the match takes over without an end in between.
            self.palette.start(self.out, base)?;
            self.out.write_all(&row.bytes[at..r.start])?;
            self.palette.paint(self.out, kind, &row.bytes[r.clone()])?;
            at = r.end;
        }
        self.palette.paint(self.out, base, &row.bytes[at..])?;
        self.end()
    }
}
