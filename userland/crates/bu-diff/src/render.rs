use super::{content, Change, Diff, Lines};
use bu_bytes::{Charset, Unit};
use std::{io::Write, ops::Range};

#[derive(Clone, Copy, Debug)]
pub enum Format {
    Normal,
    Unified(usize),
    Context(usize),
    Ed,
    ForwardEd,
    SideBySide(usize),
}
/// An ed script cannot represent an incomplete line.
#[derive(Debug)]
pub struct IncompleteEd;

pub(crate) const MISSING: &[u8] = b"\\ No newline at end of file\n";

fn address(r: &Range<usize>, unified: bool) -> String {
    let start = r.start + usize::from(!r.is_empty());
    if unified && r.len() != 1 {
        format!("{start},{}", r.len())
    } else if r.len() > 1 {
        format!("{start},{}", r.end)
    } else {
        start.to_string()
    }
}

struct Output {
    buf: Vec<u8>,
    color: bool,
}
impl Output {
    fn start(&mut self, code: u8) {
        if self.color && code != 0 {
            write!(self.buf, "\x1b[{code}m").unwrap();
        }
    }
    fn end(&mut self, code: u8) {
        if self.color && code != 0 {
            self.buf.extend(b"\x1b[0m");
        }
    }
    fn line(&mut self, code: u8, prefix: &[u8], s: &[u8]) {
        self.start(code);
        self.buf.extend(prefix);
        self.buf.extend(content(s));
        self.end(code);
        self.buf.push(b'\n');
    }
    fn data(&mut self, code: u8, prefix: &[u8], s: &[u8]) {
        self.line(code, prefix, s);
        if !s.ends_with(b"\n") {
            self.buf.extend(MISSING);
        }
    }
    fn context(&mut self, lines: &Lines, range: Range<usize>, changes: &[Change], old: bool) {
        let side = |c: &Change| if old { c.old.clone() } else { c.new.clone() };
        let (head, tail, code) = if old {
            ("***", "****", 31)
        } else {
            ("---", "----", 32)
        };
        self.line(
            36,
            b"",
            format!("{head} {} {tail}", address(&range, false)).as_bytes(),
        );
        if changes.iter().all(|c| side(c).is_empty()) {
            return;
        }
        let mut pos = range.start;
        for c in changes {
            let r = side(c);
            for s in lines.iter(pos..r.start) {
                self.data(code, b"  ", s);
            }
            let mark = if c.old.is_empty() {
                b"+ "
            } else if c.new.is_empty() {
                b"- "
            } else {
                b"! "
            };
            for s in lines.iter(r.clone()) {
                self.data(code, mark, s);
            }
            pos = r.end;
        }
        for s in lines.iter(pos..range.end) {
            self.data(code, b"  ", s);
        }
    }
}

impl Diff<'_> {
    pub fn render(
        &self,
        format: Format,
        labels: [&[u8]; 2],
        color: bool,
    ) -> Result<Vec<u8>, IncompleteEd> {
        let mut out = Output {
            buf: Vec::new(),
            color,
        };
        match format {
            Format::SideBySide(width) => self.side(&mut out, width, false, false, false, 8, false),
            Format::Ed => self.ed(&mut out.buf)?,
            Format::ForwardEd => {
                for c in self.changes.iter().filter(|c| !c.ignored) {
                    let first = c.old.start + usize::from(!c.old.is_empty());
                    write!(out.buf, "{}{first}", operation(c)).unwrap();
                    if c.old.len() > 1 {
                        write!(out.buf, " {}", c.old.end).unwrap();
                    }
                    out.buf.push(b'\n');
                    if !c.new.is_empty() {
                        // Forward scripts leave even a single dot verbatim.
                        out.buf.extend_from_slice(self.b.text(c.new.clone()));
                        out.buf.extend(b".\n");
                    }
                }
            }
            Format::Normal => {
                for c in self.changes.iter().filter(|c| !c.ignored) {
                    let cmd = operation(c);
                    out.line(
                        36,
                        b"",
                        format!("{}{cmd}{}", address(&c.old, false), address(&c.new, false))
                            .as_bytes(),
                    );
                    for s in self.a.iter(c.old.clone()) {
                        out.data(31, b"< ", s);
                    }
                    if cmd == 'c' {
                        out.buf.extend(b"---\n");
                    }
                    for s in self.b.iter(c.new.clone()) {
                        out.data(32, b"> ", s);
                    }
                }
            }
            Format::Unified(n) | Format::Context(n) if self.different() => {
                let unified = matches!(format, Format::Unified(_));
                out.line(1, if unified { b"--- " } else { b"*** " }, labels[0]);
                out.line(1, if unified { b"+++ " } else { b"--- " }, labels[1]);
                self.hunks(&mut out, n, unified);
            }
            _ => (),
        }
        Ok(out.buf)
    }

    /// The changes of each hunk with `n` lines of context.
    fn groups(&self, n: usize) -> impl Iterator<Item = &[Change]> {
        let mut rest = &self.changes[..];
        std::iter::from_fn(move || loop {
            if rest.is_empty() {
                return None;
            }
            let mut end = 1;
            while end < rest.len() {
                let gap = rest[end].old.start - rest[end - 1].old.end;
                // An ignored edit inside visible context must be included
                // or the coordinates on the two sides no longer agree.
                let ignored = rest[end].ignored;
                if (ignored && gap >= n) || gap > n.saturating_mul(2) {
                    break;
                }
                end += 1;
            }
            let (group, next) = rest.split_at(end);
            rest = next;
            if group.iter().any(|c| !c.ignored) {
                return Some(group);
            }
        })
    }

    /// How many lines of the first file are before each hunk with `n` lines of context.
    pub fn hunk_starts(&self, n: usize) -> impl Iterator<Item = usize> + '_ {
        self.groups(n).map(move |group| {
            let first = &group[0];
            first.old.start - n.min(first.old.start).min(first.new.start)
        })
    }

    fn hunks(&self, out: &mut Output, n: usize, unified: bool) {
        for group in self.groups(n) {
            let (first, last) = (&group[0], &group[group.len() - 1]);
            let before = n.min(first.old.start).min(first.new.start);
            let after = n
                .min(self.a.len() - last.old.end)
                .min(self.b.len() - last.new.end);
            let a = first.old.start - before..last.old.end + after;
            let b = first.new.start - before..last.new.end + after;
            if unified {
                out.line(
                    36,
                    b"",
                    format!("@@ -{} +{} @@", address(&a, true), address(&b, true)).as_bytes(),
                );
                let mut pos = a.start;
                for c in group {
                    for s in self.a.iter(pos..c.old.start) {
                        out.data(0, b" ", s);
                    }
                    for s in self.a.iter(c.old.clone()) {
                        out.data(31, b"-", s);
                    }
                    for s in self.b.iter(c.new.clone()) {
                        out.data(32, b"+", s);
                    }
                    pos = c.old.end;
                }
                for s in self.a.iter(pos..a.end) {
                    out.data(0, b" ", s);
                }
            } else {
                out.buf.extend(b"***************\n");
                out.context(&self.a, a, group, true);
                out.context(&self.b, b, group, false);
            }
        }
    }

    fn ed(&self, out: &mut Vec<u8>) -> Result<(), IncompleteEd> {
        for c in self.changes.iter().rev().filter(|c| !c.ignored) {
            writeln!(out, "{}{}", address(&c.old, false), operation(c)).unwrap();
            let mut open = !c.new.is_empty();
            for s in self.b.iter(c.new.clone()) {
                if !s.ends_with(b"\n") {
                    return Err(IncompleteEd);
                }
                if !open {
                    out.extend(b"a\n");
                }
                open = true;
                if s == b".\n" {
                    out.extend(b"..\n.\ns/.//\n");
                    open = false;
                } else {
                    out.extend(s);
                }
            }
            if open {
                out.extend(b".\n");
            }
        }
        Ok(())
    }

    /// Render diff -y with a tab stop every `tab` columns. Expanded tabs count
    /// from the start of each side, and the columns then need no tab stops.
    pub fn columns(
        &self,
        width: usize,
        left: bool,
        suppress: bool,
        color: bool,
        tab: usize,
        expand: bool,
    ) -> Vec<u8> {
        let mut out = Output {
            buf: Vec::new(),
            color,
        };
        self.side(&mut out, width, left, suppress, expand, tab.max(1), false);
        out.buf
    }
    /// Render sdiff columns with independent tab stops on each side.
    pub fn display_columns(
        &self,
        width: usize,
        left: bool,
        suppress: bool,
        tab: usize,
        expand: bool,
    ) -> Vec<u8> {
        let mut out = Output {
            buf: Vec::new(),
            color: false,
        };
        self.side(&mut out, width, left, suppress, expand, tab.max(1), true);
        out.buf
    }
    fn side(
        &self,
        out: &mut Output,
        width: usize,
        left_only: bool,
        suppress: bool,
        expand: bool,
        tab: usize,
        sdiff: bool,
    ) {
        let right = if expand {
            width.saturating_add(4) / 2
        } else {
            (width.saturating_add(3).saturating_add(tab) / tab / 2) * tab
        };
        let half = width.saturating_sub(right).min(right.saturating_sub(3));
        // A width without room for text still has its two marks.
        let right = if half == 0 { width } else { right };
        let gutter = (half + right).saturating_sub(1) / 2;
        let charset = Charset::of_locale();
        let mut row = |left: Option<&[u8]>, right_line: Option<&[u8]>, mark: u8| {
            if suppress && (mark == b' ' || (sdiff && matches!(mark, b'(' | b')'))) {
                return;
            }
            let (mark, right_line) = if mark == b' ' && left_only {
                (b'(', None)
            } else {
                (mark, right_line)
            };
            let code = match mark {
                b'<' => 31,
                b'>' => 32,
                _ => 0,
            };
            out.start(code);
            let l = left.unwrap_or_default();
            let r = right_line.unwrap_or_default();
            let mut col = column(charset, &mut out.buf, content(l), half, 0, tab, expand);
            if mark != b' ' {
                pad(&mut out.buf, col, gutter, tab, expand);
                out.buf.push(mark);
                col = gutter + 1;
            }
            if !content(r).is_empty() {
                pad(&mut out.buf, col, right, tab, expand);
                column(charset, &mut out.buf, content(r), half, right, tab, expand);
            }
            if l.ends_with(b"\n") || r.ends_with(b"\n") {
                out.buf.push(b'\n');
            }
            out.end(code);
        };
        let (mut i, mut j) = (0, 0);
        for c in &self.changes {
            while i < c.old.start {
                row(Some(&self.a[i]), Some(&self.b[j]), b' ');
                i += 1;
                j += 1;
            }
            for k in 0..c.old.len().max(c.new.len()) {
                let l = (k < c.old.len()).then(|| &self.a[c.old.start + k]);
                let r = (k < c.new.len()).then(|| &self.b[c.new.start + k]);
                let mark = match (l, r) {
                    (None, _) => {
                        if c.ignored {
                            b')'
                        } else {
                            b'>'
                        }
                    }
                    (_, None) => {
                        if c.ignored {
                            b'('
                        } else {
                            b'<'
                        }
                    }
                    _ if c.ignored => b' ',
                    (Some(x), Some(y)) => match (x.ends_with(b"\n"), y.ends_with(b"\n")) {
                        (false, true) => b'\\',
                        (true, false) => b'/',
                        _ => b'|',
                    },
                };
                row(l, r, mark);
            }
            i = c.old.end;
            j = c.new.end;
        }
        while i < self.a.len() {
            row(Some(&self.a[i]), Some(&self.b[j]), b' ');
            i += 1;
            j += 1;
        }
    }
}

fn operation(c: &Change) -> char {
    if c.old.is_empty() {
        'a'
    } else if c.new.is_empty() {
        'd'
    } else {
        'c'
    }
}
fn pad(out: &mut Vec<u8>, mut col: usize, to: usize, tab: usize, expand: bool) {
    while !expand && col / tab < to / tab {
        out.push(b'\t');
        col = (col / tab + 1) * tab;
    }
    out.resize(out.len() + to.saturating_sub(col), b' ');
}
/// Write what `width` columns show of a line that begins at column `start`, and return the
/// column after it. Text past the width counts on, so a backspace can lead back.
fn column(
    charset: Charset,
    out: &mut Vec<u8>,
    line: &[u8],
    width: usize,
    start: usize,
    tab: usize,
    expand: bool,
) -> usize {
    // Most lines begin with characters that take one column each, and have no others.
    let plain = |b: &u8| matches!(b, b' '..=b'~');
    let run = line.iter().take_while(|b| plain(b)).count();
    out.extend_from_slice(&line[..run.min(width)]);
    let (mut col, mut shown) = (run, run.min(width));
    for unit in charset.units(&line[run..]) {
        let c = match unit {
            Unit::Scalar(c) => c,
            // It takes no column, and in a UTF-8 locale it needs one to be free.
            Unit::Invalid(c) => {
                if col < width || charset == Charset::Bytes && col == width {
                    out.push(c);
                }
                continue;
            }
        };
        match c {
            '\t' => {
                let next = (col / tab + 1) * tab;
                if expand && col < width {
                    shown = next.min(width);
                    out.resize(out.len() + shown - col, b' ');
                } else if next < width {
                    out.push(b'\t');
                    shown = next;
                }
                col = next;
            }
            '\r' => {
                out.push(b'\r');
                pad(out, 0, start, tab, expand);
                (col, shown) = (0, 0);
            }
            '\x08' if col == 0 => {}
            '\x08' => {
                col -= 1;
                if col < width {
                    if shown > col {
                        out.push(b'\x08');
                    }
                    // It can lead back into a tab that was left out for its length.
                    out.resize(out.len() + col.saturating_sub(shown), b' ');
                    shown = col;
                }
            }
            '\0' if col == width => {}
            c => {
                col += bu_locale::wcwidth(c).max(0) as usize;
                if col <= width {
                    out.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
                    shown = col;
                }
            }
        }
    }
    shown
}
