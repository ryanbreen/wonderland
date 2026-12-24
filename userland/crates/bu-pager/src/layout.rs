//! Display cells per wcwidth(3). Terminal attributes and clipping marker
//! from the columns capture, control notation and tab stops from less(1).
use super::{
    input::Source,
    options::{Options, Processing},
    search::{column_end, Search},
};
use bu_bytes::{ByteSlice, Unit};
use std::collections::BTreeMap;
use std::io;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Position {
    pub byte: usize,
    pub row: usize,
}
impl Position {
    pub fn at(byte: usize) -> Self {
        Self { byte, row: 0 }
    }
}

pub(crate) struct Page {
    pub offsets: Vec<usize>,
    pub rows: Vec<Vec<u8>>,
    pub next: Position,
    pub end: bool,
    pub pause: bool,
}

pub(crate) struct Layout<'a, 'query> {
    pub opt: &'a Options,
    pub width: usize,
    pub height: usize,
    pub shift: usize,
    pub highlight: Option<&'query Search>,
    pub tabs: &'a [usize],
    pub header_start: usize,
    pub header_rows: usize,
    pub body: usize,
    pub unread: Option<usize>,
    pub marks: &'a BTreeMap<u8, (usize, bool)>,
}

// Accept ECMA-48 SGR and exclude cursor movement.
// OSC 8 hyperlink delimiters follow XTerm Control Sequences and less(1) -R.
fn escape(s: &[u8]) -> Option<usize> {
    if let Some(body) = s.strip_prefix(b"\x1b[") {
        let n = body
            .iter()
            .take_while(|&&c| c.is_ascii_digit() || matches!(c, b';' | b':'))
            .count();
        return (body.get(n) == Some(&b'm')).then_some(n + 3);
    }
    let body = s.strip_prefix(b"\x1b]8;")?;
    let n = body.iter().position(u8::is_ascii_control)?;
    let tail = &body[n..];
    if tail.starts_with(b"\x1b\\") {
        Some(n + 6)
    } else if tail[0] == 7 {
        Some(n + 5)
    } else {
        None
    }
}

/// U+0080 to U+009F. A terminal reads U+009B as the start of a sequence.
fn upper_control(c: char) -> bool {
    matches!(c, '\u{80}'..='\u{9f}')
}

pub fn printable(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, unit) in s.unit_indices() {
        match unit {
            Unit::Scalar(c) if c.is_ascii_control() => out.extend(caret(s[i])),
            Unit::Scalar(c) if upper_control(c) => out.extend(code_point(c)),
            Unit::Invalid(b) => out.extend(byte(b)),
            _ => out.extend_from_slice(&s[i..i + unit.width()]),
        }
    }
    out
}

/// ^X, and ESC for Escape, as less shows it.
fn caret(c: u8) -> Vec<u8> {
    if c == 27 {
        b"ESC".to_vec()
    } else {
        vec![b'^', c ^ 0x40]
    }
}

fn code_point(c: char) -> Vec<u8> {
    format!("<U+{:04X}>", u32::from(c)).into_bytes()
}

fn byte(b: u8) -> Vec<u8> {
    format!("<{b:02X}>").into_bytes()
}

/// What is in effect on a terminal: for each thing a sequence of ECMA-48's SGR
/// can set, such as the background, the parameters that set it last. So a long
/// line does not repeat every sequence before a place in each of its rows.
#[derive(Clone, Default)]
struct Pen<'a>(Vec<(u32, &'a [u8])>);

impl<'a> Pen<'a> {
    fn take_up(&mut self, sequence: &'a [u8]) {
        let body = sequence.strip_prefix(b"\x1b[");
        let Some(body) = body.and_then(|s| s.strip_suffix(b"m")) else {
            return;
        };
        let value = |text: &[u8]| {
            let digits = text.split(|&b| b == b':').next().unwrap_or_default();
            digits.iter().fold(0u32, |n, b| {
                n.saturating_mul(10)
                    .saturating_add(u32::from(b.wrapping_sub(b'0')))
            })
        };
        let mut rest = body;
        loop {
            let end = |text: &[u8]| text.iter().position(|&b| b == b';').unwrap_or(text.len());
            let mut n = end(rest);
            let code = value(&rest[..n]);
            // A color from the table, or one by its parts, takes more
            // parameters unless colons join them.
            if matches!(code, 38 | 48 | 58) && !rest[..n].contains(&b':') {
                let kind = rest.get(n + 1..).unwrap_or_default();
                let more = match value(&kind[..end(kind)]) {
                    5 => 2,
                    2 => 4,
                    _ => 0,
                };
                for _ in 0..more {
                    if n < rest.len() {
                        n += 1 + end(&rest[n + 1..]);
                    }
                }
            }
            self.set(code, &rest[..n]);
            match rest.get(n + 1..) {
                Some(more) => rest = more,
                None => break,
            }
        }
    }

    fn set(&mut self, code: u32, parameters: &'a [u8]) {
        let (thing, on) = match code {
            0 => return self.0.clear(),
            // Bold and dim have one end, and so have the two kinds of blinking.
            22 => {
                self.0.retain(|(thing, _)| !matches!(thing, 1 | 2));
                return;
            }
            6 => (5, true),
            21 => (4, true),
            10..=19 => (10, code != 10),
            23..=29 => (code - 20, false),
            30..=39 | 90..=97 => (30, code != 39),
            40..=49 | 100..=107 => (40, code != 49),
            58 | 59 => (58, code != 59),
            _ => (code, true),
        };
        self.0.retain(|(old, _)| *old != thing);
        if on {
            self.0.push((thing, parameters));
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let parts = self.0.iter();
        parts
            .flat_map(|(_, parameters)| [&b"\x1b["[..], parameters, b"m"].concat())
            .collect()
    }
}

impl Layout<'_, '_> {
    /// Text that is shifted is cut at the right edge, with or without -S.
    fn chop(&self) -> bool {
        self.opt.chop || self.shift > 0
    }

    fn render(
        &self,
        text: &[u8],
        number: Option<usize>,
        at: usize,
        header: bool,
    ) -> io::Result<Vec<Vec<u8>>> {
        let opt = self.opt;
        let mut line = Vec::new();
        let mut width = self.width;
        let mut rows = Vec::new();
        let unread = self.unread == Some(at);
        let query = self.highlight.filter(|q| {
            !(opt.no_highlight
                || q.invert
                || opt.one_match && q.hit != Some(at)
                || header && opt.skip_lines)
        });
        let from = if opt.skip_columns {
            column_end(text, opt.columns)
        } else {
            0
        };
        let mut active = match query {
            Some(q) => q.range(text, from)?,
            None => None,
        };
        let mark = self
            .marks
            .iter()
            .filter(|(_, mark)| mark.0 == at)
            .map(|(&key, _)| key)
            .min_by_key(|key| (key.is_ascii_uppercase(), *key));
        if opt.status {
            let size = opt.status_width.min(width.saturating_sub(1));
            let symbol = if let Some(r) = &active {
                let right = self.shift.saturating_add(width.saturating_sub(
                    size + if opt.number {
                        opt.number_width.min(width) + 1
                    } else {
                        0
                    },
                ));
                // Where the matches lie, the ones off the screen included.
                let (mut before, mut after) = (false, false);
                let mut next = Some(r.clone());
                while let (Some(r), Some(q)) = (next, query) {
                    before |= bu_screen::columns(&text[..r.start]) < self.shift;
                    after = bu_screen::columns(&text[..r.end]) > right;
                    if after {
                        break;
                    }
                    next = q.range(text, r.end.max(r.start + 1).min(text.len()))?;
                    if next.as_ref().is_some_and(|n| n.start <= r.start) {
                        break;
                    }
                }
                match (before, after) {
                    (true, true) => b'=',
                    (true, false) => b'<',
                    (false, true) => b'>',
                    _ => b'*',
                }
            } else {
                mark.unwrap_or(b' ')
            };
            if size > 0 {
                if symbol != b' ' || unread {
                    line.extend_from_slice(&opt.style(if unread {
                        b'W'
                    } else if symbol.is_ascii_alphabetic() {
                        b'M'
                    } else {
                        b'S'
                    }));
                    line.push(symbol);
                    line.extend_from_slice(b"\x1b[m");
                    line.resize(line.len() + size - 1, b' ');
                } else {
                    line.resize(size, b' ')
                }
                width -= size;
            }
        }
        // The rows after a long line's first have the same margin, without a
        // mark or a match in the status column.
        let mut margin = vec![b' '; self.width - width];
        if opt.number {
            let start = line.len();
            let digits = match number {
                Some(0) => String::new(),
                Some(n) => n.to_string(),
                None => "?".to_owned(),
            };
            let field = opt.number_width.min(width);
            line.resize(line.len() + field.saturating_sub(digits.len()), b' ');
            width = width.saturating_sub(digits.len().max(field) + 1).max(1);
            line.extend_from_slice(&opt.style(b'N'));
            line.extend_from_slice(digits.as_bytes());
            line.extend_from_slice(b"\x1b[m ");
            margin.extend_from_slice(&line[start..]);
        }
        let highlight = (unread && !opt.status) || opt.status_line && (unread || mark.is_some());
        let mut cell = 0usize;
        let mut offset = 0;
        let mut last = 0;
        let mut colored = false;
        let mut link = false;
        // The colors and fonts in effect. They end before a margin, and the
        // row takes them up again after it.
        let mut pen = Pen::default();
        let end_row = |line: &mut Vec<u8>, pen: &Pen| {
            let mut row = std::mem::replace(line, margin.clone());
            if !margin.is_empty() && !pen.0.is_empty() {
                row.extend_from_slice(b"\x1b[m");
                line.extend(pen.bytes());
            }
            row
        };
        let mut skip = self.shift;
        let mut original = 0usize;
        let mut word: Option<(usize, usize, Pen)> = None;
        let bs = opt.bs.unwrap_or(opt.special);
        let cr = opt.cr.unwrap_or(opt.special);
        let tab = opt.tab.unwrap_or(opt.special);
        let mut alone = opt.one_match;
        while offset < text.len() {
            let tail = &text[offset..];
            if opt.ansi && tail[0] == 27 {
                if let Some(n) = escape(tail) {
                    link |= tail.starts_with(b"\x1b]");
                    colored = true;
                    line.extend_from_slice(&tail[..n]);
                    pen.take_up(&tail[..n]);
                    offset += n;
                    continue;
                }
            }
            let unit = tail.units().next().expect("nonempty input");
            let bytes = &tail[..unit.width()];
            let mut consumed = bytes.len();
            let mut effect = None;
            let code;
            let spaces;
            let (part, cols) = match unit {
                Unit::Scalar('\t') if tab != Processing::Control => {
                    let stops = self.tabs;
                    let last = *stops.last().unwrap_or(&8);
                    let step = last - stops.iter().rev().nth(1).copied().unwrap_or(0);
                    let cols = stops.iter().find(|&&n| n > original).map_or_else(
                        || step - original.saturating_sub(last) % step,
                        |n| n - original,
                    );
                    spaces = vec![b' '; cols.min(self.width)];
                    (spaces.as_slice(), cols.min(self.width))
                }
                Unit::Scalar('\x08') if bs == Processing::Raw => (bytes, 0),
                Unit::Scalar('\r') if cr == Processing::Raw => (bytes, 0),
                Unit::Scalar(c) if c.is_ascii_control() && !opt.raw => {
                    // less(1), NATIONAL CHARACTER SETS and -D (C).
                    effect = (!opt.more).then_some(b'C');
                    code = if opt.more {
                        vec![b'^', bytes[0] ^ 0x40]
                    } else {
                        caret(bytes[0])
                    };
                    (&code[..], code.len())
                }
                // The less 668 capture shows both as codes, and more(1) shows neither.
                Unit::Scalar(c) if upper_control(c) && !opt.raw && !opt.more => {
                    effect = Some(b'B');
                    code = code_point(c);
                    (&code[..], code.len())
                }
                Unit::Invalid(b) if !opt.more => {
                    effect = Some(b'C');
                    code = byte(b);
                    (&code[..], code.len())
                }
                _ if !opt.more
                    && bs == Processing::Normal
                    && tail.get(consumed) == Some(&8)
                    && tail.len() > consumed + 1 =>
                {
                    let next = &tail[consumed + 1..];
                    let next_unit = next.units().next().expect("overstrike");
                    // less 668 drops the first character and shows a control or a malformed
                    // byte after the backspace as it does anywhere else.
                    if !matches!(next_unit, Unit::Scalar(c) if !c.is_control()) {
                        offset += consumed + 1;
                        continue;
                    }
                    let after = &next[..next_unit.width()];
                    consumed += 1 + after.len();
                    let display = if after == b"_" { bytes } else { after };
                    if after == b"_" || bytes == b"_" {
                        effect = Some(b'u')
                    } else if bytes == after {
                        effect = Some(b'd')
                    }
                    (display, bu_screen::columns(display))
                }
                Unit::Scalar(c) => (bytes, bu_locale::wcwidth(c).max(0) as usize),
                Unit::Invalid(_) => (bytes, 1),
            };
            let pinned = original < opt.columns;
            original = original.saturating_add(cols);
            if !pinned && skip > 0 {
                skip = skip.saturating_sub(cols);
                offset += consumed;
                continue;
            }
            if cell + cols > width && !opt.logical {
                if self.chop() {
                    if !opt.marker.is_empty() {
                        if cell == width {
                            line.truncate(last)
                        }
                        let (attr, marker) = match opt.marker.as_slice() {
                            [b'*', kind, rest @ ..] => (*kind, rest),
                            other => (b'R', other),
                        };
                        line.extend_from_slice(&opt.style(attr));
                        line.extend_from_slice(marker);
                        line.extend_from_slice(b"\x1b[m");
                    }
                    break;
                }
                if cell > 0 {
                    if opt.wrap && tail[0].is_ascii_whitespace() {
                        rows.push(end_row(&mut line, &pen));
                        cell = 0;
                        word = None;
                        offset += consumed;
                        continue;
                    }
                    if let Some((boundary, used, before)) = word.take() {
                        let remainder = line.split_off(boundary);
                        rows.push(end_row(&mut line, &before));
                        line.extend_from_slice(&remainder);
                        cell -= used;
                    } else {
                        rows.push(end_row(&mut line, &pen));
                        cell = 0;
                    }
                }
            }
            if cols > 0 {
                last = line.len()
            }
            if active.as_ref().is_some_and(|r| offset >= r.end) {
                active = if alone {
                    None
                } else if let Some(q) = query {
                    q.range(text, offset)?
                } else {
                    None
                };
                alone = false;
            }
            let selected = active.as_ref().is_some_and(|r| r.contains(&offset));
            if selected {
                effect = Some(b'S')
            } else if (header || pinned) && !opt.more && opt.use_color {
                effect = Some(b'H')
            }
            let mut standout = selected && !opt.use_color;
            if let Some(kind) = effect {
                let style = opt.style(kind);
                standout |= matches!(kind, b'B' | b'C') && *style == *b"\x1b[7m";
                line.extend_from_slice(&style)
            }
            line.extend_from_slice(part);
            if effect.is_some() {
                line.extend_from_slice(if standout { b"\x1b[27m" } else { b"\x1b[m" })
            }
            cell += cols;
            if opt.wrap && matches!(tail[0], b' ' | b'\t') {
                word = Some((line.len(), cell, pen.clone()))
            }
            offset += consumed;
        }
        if link {
            line.extend_from_slice(b"\x1b]8;;\x1b\\")
        }
        if colored {
            line.extend_from_slice(b"\x1b[m")
        }
        rows.push(line);
        if highlight {
            for row in &mut rows {
                if opt.status_line {
                    let pad = self.width.saturating_sub(bu_screen::columns(row) + 1);
                    row.resize(row.len() + pad, b' ');
                }
                row.splice(..0, opt.style(b'W').iter().copied());
                row.extend_from_slice(b"\x1b[m");
            }
        }
        Ok(rows)
    }

    pub fn frame(&self, src: &mut Source, top: Position) -> io::Result<Page> {
        let mut page = self.page(src, top, self.height)?;
        if self.body > self.header_start {
            let mut head = self.page(src, Position::at(self.header_start), self.header_rows)?;
            head.rows.append(&mut page.rows);
            head.offsets.append(&mut page.offsets);
            page.rows = head.rows;
            page.offsets = head.offsets;
        }
        Ok(page)
    }

    pub fn place(&self, src: &mut Source, at: usize) -> io::Result<Position> {
        let target = self
            .opt
            .target(self.height.saturating_add(self.header_rows))
            .saturating_sub(self.header_rows);
        self.back(src, Position::at(at.max(self.body)), target)
    }

    pub fn page(&self, src: &mut Source, top: Position, limit: usize) -> io::Result<Page> {
        let mut rows = Vec::new();
        let mut next = top;
        let mut offsets = Vec::new();
        let mut blank = self.opt.squeeze && src.blank_before(top.byte)?;
        let mut pause = false;
        let mut n = if self.opt.number {
            src.number(top.byte)?
        } else {
            None
        };
        while next.byte < src.len && rows.len() < limit {
            let end = src.next(next.byte, !self.chop() && !self.opt.logical)?;
            // Do not allocate the invisible suffix of a chopped line.
            let visible = if self.chop() {
                let window = next.byte.saturating_add(self.shift).min(end);
                src.next(window, true)?.min(end)
            } else {
                end
            };
            let text = src.text(next.byte, visible)?;
            if !(self.opt.squeeze && blank && text.is_empty()) {
                let number = if self.opt.unnumbered {
                    n.map(|v| v.saturating_sub(self.opt.header))
                } else {
                    n
                };
                let lines = self.render(&text, number, next.byte, next.byte < self.body)?;
                let skip = next.row.min(lines.len() - 1);
                let take = (limit - rows.len()).min(lines.len() - skip);
                let split = skip + take < lines.len();
                offsets.extend(std::iter::repeat_n(next.byte, take));
                rows.extend(lines.into_iter().skip(skip).take(take));
                if split {
                    next.row = skip + take;
                    break;
                }
                blank = text.is_empty();
                pause = self.opt.more && !self.opt.no_pause && text.contains(&b'\x0c');
            }
            next = Position::at(end);
            n = n.map(|n| n + 1);
            if pause {
                break;
            }
        }
        Ok(Page {
            offsets,
            rows,
            next,
            end: src.eof && next.byte >= src.len,
            pause,
        })
    }

    pub fn back(
        &self,
        src: &mut Source,
        mut pos: Position,
        mut count: usize,
    ) -> io::Result<Position> {
        while count > pos.row && pos.byte > self.body {
            count -= pos.row;
            let start = src.prev(pos.byte, !self.opt.logical)?.max(self.body);
            let text = src.text(start, pos.byte)?;
            let number = if self.opt.number {
                src.number(start)?
            } else {
                None
            };
            pos = Position {
                byte: start,
                row: self.render(&text, number, start, false)?.len(),
            };
        }
        pos.row = pos.row.saturating_sub(count);
        Ok(pos)
    }

    /// The columns of the longest line on a page.
    pub fn widest(&self, src: &mut Source, page: &Page) -> io::Result<usize> {
        let mut most = 0;
        for &at in &page.offsets {
            let end = src.next(at, true)?;
            most = most.max(bu_screen::columns(&src.text(at, end)?));
        }
        Ok(most)
    }

    pub fn last(&self, src: &mut Source) -> io::Result<Position> {
        self.back(src, Position::at(src.len), self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_colors_stay_in_effect() {
        let pen = |sequences: &[&str]| {
            let mut pen = Pen::default();
            for sequence in sequences {
                pen.take_up(sequence.as_bytes());
            }
            String::from_utf8(pen.bytes()).unwrap()
        };
        let colors: Vec<_> = (0..200).map(|i| format!("\x1b[38;5;{i}m")).collect();
        let mut line = vec!["\x1b[1;44m"];
        line.extend(colors.iter().map(String::as_str));
        assert_eq!(pen(&line), "\x1b[1m\x1b[44m\x1b[38;5;199m");
        let rgb = "\x1b[3;38;2;1;0;3;48:2::4:5:6;4m";
        let whole = "\x1b[3m\x1b[38;2;1;0;3m\x1b[48:2::4:5:6m\x1b[4m";
        assert_eq!(pen(&[rgb]), whole);
        assert_eq!(pen(&[rgb, "\x1b[39;23m"]), "\x1b[48:2::4:5:6m\x1b[4m");
        assert_eq!(pen(&["\x1b[1m\x1b[2m", "\x1b[0;7m"]), "\x1b[7m");
        assert_eq!(pen(&["\x1b[1m", "\x1b[m"]), "");
        assert_eq!(pen(&["\x1b[1m", "\x1b[K", "\x1b[38m"]), "\x1b[1m\x1b[38m");
    }
}
