//! Display cells per wcwidth(3). Terminal attributes and clipping marker
//! from the columns capture, control notation and tab stops from less(1).
use super::{
    charset::unprintable,
    filter,
    glyph::{Ruler, BOTH},
    input::Source,
    options::{Options, Processing},
    plain::Sequence,
    search::{self, column_end, Search},
};
use bu_bytes::{ByteSlice, Unit};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::{io, ops::Range};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Position {
    pub byte: usize,
    pub row: usize,
    /// Rows above the start of the text, where nothing is.
    pub lead: usize,
}
impl Position {
    pub fn at(byte: usize) -> Self {
        Self {
            byte,
            ..Self::default()
        }
    }
}

/// A row of text: the byte that its line starts at, and the byte that it starts at.
pub(crate) type Place = (usize, usize);

pub(crate) struct Page {
    pub offsets: Vec<usize>,
    /// What each row of the screen has, for the mouse and for links. An empty row
    /// above the text has nothing.
    pub places: Vec<Option<Place>>,
    /// The byte that each row starts at, which can be inside a line.
    pub starts: Vec<usize>,
    pub rows: Vec<Vec<u8>>,
    pub next: Position,
    /// The byte that follows the last row, which can be inside a line.
    pub below: usize,
    pub end: bool,
    /// The prompt follows the text, without empty rows up to the last one.
    pub short: bool,
    /// Whether the first row of the text lies above the start of it.
    pub lead: usize,
    /// How many of the rows are the header.
    pub header: usize,
}
impl Page {
    /// Put the text at the bottom of the screen, as a short file is shown.
    pub fn lower(&mut self, height: usize) {
        let above = height.saturating_sub(self.places.len());
        let empty = std::iter::repeat_n(None, above);
        self.places.splice(0..0, empty);
    }

    /// The first line of text below the header, and the last one, where the
    /// top and the bottom row have text.
    pub fn edges(&self, header: usize, height: usize) -> (Option<usize>, Option<usize>) {
        let text = self.offsets.get(header..).unwrap_or_default();
        let top = text.first().filter(|_| self.lead == 0);
        let bottom = text.last().filter(|_| text.len() >= height);
        (top.copied(), bottom.copied())
    }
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
    /// The header line that is underlined.
    pub underline: Option<usize>,
    pub marks: &'a BTreeMap<u8, (usize, bool)>,
    /// The link that is selected: its line, and where its text starts and ends there.
    pub link: Option<(usize, usize, usize)>,
}

/// Whether a terminal would act on any character.
pub fn unprintable_in(s: &[u8]) -> bool {
    let acts = |unit| matches!(unit, Unit::Scalar(c) if c.is_control());
    s.unit_indices().any(|(_, unit)| acts(unit))
}

pub fn printable(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, unit) in s.unit_indices() {
        match unit {
            Unit::Scalar(c) if c.is_ascii_control() => out.extend(caret(s[i])),
            // A terminal reads U+009B as the start of a sequence.
            Unit::Scalar(c) if unprintable(c) => out.extend(code_point(c)),
            Unit::Invalid(b) => out.extend(byte(b)),
            _ => out.extend_from_slice(&s[i..i + unit.width()]),
        }
    }
    out
}

/// ^X, and ESC for Escape, as less shows it.
pub(super) fn caret(c: u8) -> Vec<u8> {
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

    fn reverses(&self) -> bool {
        self.0.iter().any(|(thing, _)| *thing == 7)
    }

    fn bytes(&self) -> Vec<u8> {
        let parts = self.0.iter();
        parts
            .flat_map(|(_, parameters)| [&b"\x1b["[..], parameters, b"m"].concat())
            .collect()
    }
}

/// Put a style under a row from `from` on, whatever attributes the text there has.
fn lay(row: &mut Vec<u8>, from: usize, style: &[u8]) {
    let text = row.split_off(from.min(row.len()));
    row.extend_from_slice(style);
    let mut rest = &text[..];
    while let Some(at) = rest.iter().position(|&c| c == b'm') {
        let (part, after) = rest.split_at(at + 1);
        row.extend_from_slice(part);
        if let Some(escape) = part.iter().rposition(|&c| c == 27) {
            let sequence = &part[escape..];
            if matches!(sequence, b"\x1b[m" | b"\x1b[0m" | b"\x1b[24m" | b"\x1b[27m") {
                row.extend_from_slice(style)
            }
        }
        rest = after;
    }
    row.extend_from_slice(rest);
    row.extend_from_slice(b"\x1b[m");
}

/// Where the matches in a line lie.
fn matches(q: &search::Line, text: &[u8], mut from: usize) -> io::Result<Vec<Range<usize>>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut last = None;
    while let Some(r) = q.range(from)? {
        // Past the end, a pattern that matches nothing at all matches again.
        if last.is_some_and(|last| r.start <= last) {
            break;
        }
        last = Some(r.start);
        from = q.after(text, &r);
        if !r.is_empty() {
            found.push(r);
        }
    }
    Ok(found)
}

impl Layout<'_, '_> {
    /// The columns that are left for text beside the status column and the numbers.
    pub fn columns(&self) -> usize {
        let opt = self.opt;
        let mut width = self.width;
        if opt.status {
            width -= opt.status_width.min(width.saturating_sub(1))
        }
        if opt.number {
            width = width.saturating_sub(opt.number_width.min(width) + 1).max(1)
        }
        width
    }

    fn ruler(&self) -> Ruler<'_> {
        Ruler {
            opt: self.opt,
            tabs: self.tabs,
        }
    }

    /// Text that is shifted is cut at the right edge, with or without -S.
    fn chop(&self) -> bool {
        self.opt.chops() || self.shift > 0
    }

    fn render(
        &self,
        text: &[u8],
        number: Option<usize>,
        at: usize,
        header: bool,
        starts: &mut Vec<usize>,
    ) -> io::Result<Vec<Vec<u8>>> {
        let opt = self.opt;
        starts.clear();
        let mut line = Vec::new();
        let mut width = self.width;
        let mut rows: Vec<Vec<u8>> = Vec::new();
        let unread = self.unread == Some(at);
        let mark = self
            .marks
            .iter()
            .filter(|(_, mark)| mark.0 == at)
            .map(|(&key, _)| key)
            .min_by_key(|key| (key.is_ascii_uppercase(), *key));
        let highlight = (unread && !opt.status) || opt.status_line && (unread || mark.is_some());
        let query = self.highlight.filter(|q| {
            !(opt.no_highlight
                || unread && highlight && mark.is_none()
                || opt.one_match && !opt.status && q.hit != Some(at)
                || header && opt.skip_lines)
        });
        let from = if opt.skip_columns {
            column_end(text, opt.columns)
        } else {
            0
        };
        let query = query.map(|q| q.on(text));
        let mut active = match &query {
            Some(q) => q.range(from)?,
            None => None,
        };
        let size = if opt.status {
            opt.status_width.min(width.saturating_sub(1))
        } else {
            0
        };
        width -= size;
        // The rows after a long line's first have the same margin.
        let mut margin = Vec::new();
        if opt.number {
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
            margin.clone_from(&line);
        }
        let first = line.len();
        let mut cell = 0usize;
        let mut offset = 0;
        // Where the last character starts, and what came before it.
        let mut last = (0, 0, (0, 0, 0));
        let mut limit = width;
        let mut colored = false;
        let mut link = false;
        let link_text = self
            .link
            .filter(|link| link.0 == at)
            .map(|(_, start, end)| start..end);
        // The colors and fonts in effect. They end with a row, which can be the
        // last one on the screen, and the next row takes them up again. So does
        // the text after a match, but after a colored code they are lost.
        let mut lost = false;
        let mut pen = Pen::default();
        // Where a sequence ends that -r sends as it is.
        let mut sent = 0;
        let end_row = |line: &mut Vec<u8>, pen: &Pen| {
            let mut row = std::mem::replace(line, margin.clone());
            if !pen.0.is_empty() {
                row.extend_from_slice(b"\x1b[m");
                line.extend(pen.bytes());
            }
            row
        };
        let mut skip = self.shift;
        let mut original = 0usize;
        let mut word: Option<(usize, usize, Pen, usize)> = None;
        let bs = opt.bs.unwrap_or(opt.special);
        let ruler = self.ruler();
        let simple = !opt.charset.is_bytes()
            && link_text.is_none()
            && !opt.wrap
            && !header
            && opt.columns == 0;
        while offset < text.len() {
            let tail = &text[offset..];
            if simple && skip == 0 {
                // Most text is ASCII that shows as it is, up to the next match and the edge.
                let calm = active.as_ref().map_or(text.len(), |r| r.start);
                let room = limit.saturating_sub(cell).min(calm.saturating_sub(offset));
                let ascii = tail.iter().take(room);
                let n = ascii.take_while(|b| matches!(b, b' '..=b'~')).count();
                // A backspace is about the character before it.
                let n = n.saturating_sub(usize::from(tail.get(n) == Some(&8)));
                if let Some(rest) = n.checked_sub(1) {
                    last = (
                        line.len() + rest,
                        cell + rest,
                        (offset + rest, original + rest, 0),
                    );
                    line.extend_from_slice(&tail[..n]);
                    cell += n;
                    original += n;
                    offset += n;
                    continue;
                }
            }
            if opt.ansi && tail[0] == 27 {
                match opt.sequences.at(tail) {
                    Sequence::Sent(n) => {
                        link |= tail.starts_with(b"\x1b]");
                        colored = true;
                        line.extend_from_slice(&tail[..n]);
                        pen.take_up(&tail[..n]);
                        offset += n;
                    }
                    Sequence::LeftOut(n) => offset += n,
                }
                continue;
            }
            let Some(glyph) = ruler.glyph(tail, original) else {
                break;
            };
            let (mut cols, mut consumed, mut effect) = (glyph.cols, glyph.consumed, glyph.effect);
            if glyph.part.is_empty() && cols == 0 {
                offset += consumed;
                continue;
            }
            let tab = glyph.part.is_empty();
            let mut part = glyph.part;
            if tab && !self.chop() {
                cols = cols.min(self.width);
            }
            let before = (offset, original, skip);
            let pinned = original < opt.columns;
            original = original.saturating_add(cols);
            if !pinned && skip > 0 {
                if cols <= skip {
                    skip = skip.saturating_sub(cols);
                    offset += consumed;
                    continue;
                }
                // The end of a tab or of a code, or half of a wide character, is
                // on the screen.
                if part.len() == cols {
                    part = Cow::Owned(part[skip..].to_vec());
                } else if !tab {
                    part = Cow::Borrowed(b" ");
                    effect = Some(b'R');
                }
                cols -= skip;
                skip = 0;
            }
            if tab {
                part = Cow::Owned(vec![b' '; cols.min(self.width)]);
            }
            if cell + cols > limit {
                if self.chop() {
                    let marker = usize::from(!opt.marker.is_empty());
                    if cell > width - marker {
                        // The mark takes the last column from what is there.
                        line.truncate(last.0);
                        cell = last.1;
                        (offset, original, skip) = last.2;
                        limit = width - marker;
                        continue;
                    }
                    let room = width - marker - cell;
                    if room > 0 && (tab || part.len() == cols) {
                        // The start of a tab or of a code is on the screen.
                        part = Cow::Owned(part[..room].to_vec());
                        cols = room;
                        consumed = 0;
                        original = before.1;
                    } else {
                        line.resize(line.len() + room, b' ');
                        if !opt.marker.is_empty() {
                            let (attr, marker) = match opt.marker.as_slice() {
                                [b'*', kind, rest @ ..] => (*kind, rest),
                                other => (b'R', other),
                            };
                            if link {
                                line.extend_from_slice(b"\x1b]8;;\x1b\\");
                            }
                            if colored {
                                line.extend_from_slice(b"\x1b[m");
                            }
                            line.extend_from_slice(&opt.style(attr));
                            line.extend_from_slice(marker);
                            line.extend_from_slice(b"\x1b[m");
                        }
                        break;
                    }
                } else if cell > 0 {
                    // Tab stops count from where the row starts.
                    original = cols;
                    if opt.wrap && tail[0].is_ascii_whitespace() {
                        starts.push(offset + consumed);
                        original = 0;
                        rows.push(end_row(&mut line, &pen));
                        cell = 0;
                        word = None;
                        offset += consumed;
                        continue;
                    }
                    if let Some((boundary, used, before, at)) = word.take() {
                        starts.push(at);
                        let remainder = line.split_off(boundary);
                        rows.push(end_row(&mut line, &before));
                        line.extend_from_slice(&remainder);
                        cell -= used;
                        original += cell;
                    } else {
                        starts.push(offset);
                        rows.push(end_row(&mut line, &pen));
                        cell = 0;
                        if tail[0] == b'\t' {
                            original = 0;
                            continue;
                        }
                    }
                }
            }
            if cols > 0 {
                last = (line.len(), cell, before)
            }
            while let Some(r) = active.as_ref().filter(|r| offset >= r.end) {
                // The next match can start where nothing is shown. Measured: a search for
                // lines without a match shows only the first one of each line.
                active = match &query {
                    Some(q) if !self.highlight.is_some_and(|q| q.invert) => {
                        q.range(q.after(text, r))?
                    }
                    _ => None,
                };
            }
            if tail[0] == 27 && *part == [27] {
                sent = offset + opt.sequences.at(tail).len();
            }
            // The style of a match would take a sequence apart.
            let linked = link_text.as_ref().is_some_and(|r| r.contains(&offset));
            let selected =
                offset >= sent && (linked || active.as_ref().is_some_and(|r| r.contains(&offset)));
            let mut font = None;
            if selected {
                // A match in a bold word is bold as well.
                font = effect.filter(|kind| matches!(*kind, b'd' | b'u' | BOTH));
                effect = Some(b'S')
            } else if (header || pinned) && opt.use_color && opt.colors.contains_key(&b'H') {
                effect = Some(b'H')
            }
            let mut standout =
                selected && !opt.use_color && font.is_none() && *opt.style(b's') == *b"\x1b[7m";
            if let Some(kind) = font {
                line.extend_from_slice(&opt.style(kind))
            }
            if let Some(kind) = effect {
                let style = opt.style(kind);
                standout |= matches!(kind, b'B' | b'C') && *style == *b"\x1b[7m";
                line.extend_from_slice(&style)
            }
            line.extend_from_slice(&part);
            if effect.is_some() {
                line.extend_from_slice(if standout { b"\x1b[27m" } else { b"\x1b[m" });
                if standout && pen.reverses() {
                    line.extend_from_slice(b"\x1b[7m");
                }
                lost |= !standout && matches!(effect, Some(b'B' | b'C'));
                let ends = active.as_ref().is_none_or(|r| r.end <= offset + consumed);
                if !standout && (!lost || selected && ends) {
                    line.extend(pen.bytes());
                    lost = false;
                }
            }
            cell += cols;
            if tail[0] == 8 && bs == Processing::Raw {
                cell = cell.saturating_sub(1);
                original = original.saturating_sub(1);
            }
            if opt.wrap && matches!(tail[0], b' ' | b'\t') {
                word = Some((line.len(), cell, pen.clone(), offset + consumed))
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
        if header && self.underline == Some(at) {
            // Some rows below the header are not on the screen.
            for (i, row) in rows.iter_mut().enumerate() {
                let from = if i == 0 { first } else { margin.len() };
                lay(row, from, &opt.style(b'u'));
            }
        }
        if highlight {
            let style = opt.style(if mark.is_some() { b'M' } else { b'W' });
            for (i, row) in rows.iter_mut().enumerate() {
                let used = size + bu_screen::columns(row) + 1;
                let from = if i == 0 { first } else { margin.len() };
                if opt.status_line {
                    row.resize(row.len() + self.width.saturating_sub(used), b' ');
                } else if row.len() == from {
                    row.push(b' ');
                }
                lay(row, from, &style);
            }
        }
        if size > 0 {
            let mut found = match &query {
                Some(q) => matches(q, text, from)?,
                None => Vec::new(),
            };
            found.extend(link_text);
            found.sort_unstable_by_key(|r| r.start);
            for (i, row) in rows.iter_mut().enumerate() {
                let start = if i == 0 { 0 } else { starts[i - 1] };
                let end = starts.get(i).copied().unwrap_or(text.len());
                let symbol = if self.chop() {
                    self.symbol(text, &found)
                } else {
                    let here = |r: &Range<usize>| r.start < end && r.end > start;
                    found.iter().any(here).then_some(b'*')
                };
                let symbol = symbol.or(mark).unwrap_or(b' ');
                row.splice(..0, self.status(symbol, unread, size));
            }
        }
        Ok(rows)
    }

    /// What the status column says about the matches in a line that is cut, the
    /// ones off the screen included.
    fn symbol(&self, text: &[u8], found: &[Range<usize>]) -> Option<u8> {
        let ruler = self.ruler();
        let right = self.shift.saturating_add(self.columns());
        let (first, last) = (found.first()?, found.last()?);
        let before = ruler.columns(text, first.start) < self.shift;
        let after = ruler.columns(text, last.end) > right;
        if self.shift > 0 && ruler.columns(text, text.len()) <= self.shift {
            // Nothing of the line is on the screen.
            return None;
        }
        if !self.opt.chops() {
            // Only -S says where the matches off the screen are.
            let shown = found.iter().any(|r| {
                ruler.columns(text, r.start) < right && ruler.columns(text, r.end) > self.shift
            });
            return shown.then_some(b'*');
        }
        Some(match (before, after) {
            (true, true) => b'=',
            (true, false) => b'<',
            (false, true) => b'>',
            _ => b'*',
        })
    }

    /// The byte of a line that is in a column of the screen, in the row that starts with
    /// the byte `start` of the line.
    pub fn byte_at(&self, text: &[u8], start: usize, column: usize) -> Option<usize> {
        let ruler = self.ruler();
        let gutter = self.width - self.columns();
        let wanted = column.checked_sub(gutter)?.saturating_add(self.shift);
        let mut cell = 0;
        let mut offset = start;
        while offset < text.len() {
            let tail = &text[offset..];
            if self.opt.ansi && tail[0] == 27 {
                offset += self.opt.sequences.at(tail).len();
                continue;
            }
            let glyph = ruler.glyph(tail, cell)?;
            cell += glyph.cols;
            if cell > wanted {
                return Some(offset);
            }
            offset += glyph.consumed.max(1);
        }
        None
    }

    fn status(&self, symbol: u8, unread: bool, size: usize) -> Vec<u8> {
        let mut column = Vec::new();
        if symbol != b' ' || unread {
            column.extend_from_slice(&self.opt.style(match symbol {
                b' ' => b'W',
                b'a'..=b'z' | b'A'..=b'Z' => b'M',
                _ => b'S',
            }));
            column.push(symbol);
            column.extend_from_slice(b"\x1b[m");
            column.resize(column.len() + size - 1, b' ');
        } else {
            column.resize(size, b' ')
        }
        column
    }

    pub fn frame(&self, src: &mut Source, top: Position) -> io::Result<Page> {
        let mut page = self.page(src, top, self.height)?;
        if self.body > self.header_start {
            let last = src.prev(self.body, false)?;
            let first = self.visible(src, Position::at(self.body))?;
            let head = Layout {
                underline: Some(last).filter(|_| top.lead == 0 && top != first),
                ..*self
            };
            let mut head = head.head(src)?;
            page.header = head.rows.len();
            page.places.splice(0..0, head.places);
            if top.lead == 0 {
                // A prompt counts from the rows that the header covers.
                let whole = self.whole();
                let covered = whole.back_over(src, top, self.header_rows)?;
                if covered.lead == 0 {
                    head.starts = whole.page(src, covered, self.header_rows)?.starts;
                }
            }
            head.rows.append(&mut page.rows);
            head.offsets.append(&mut page.offsets);
            head.starts.append(&mut page.starts);
            page.rows = head.rows;
            page.offsets = head.offsets;
            page.starts = head.starts;
        }
        Ok(page)
    }

    /// The same text without a header that stays.
    fn whole(&self) -> Self {
        Layout {
            body: self.header_start,
            ..*self
        }
    }

    /// The place that the first row of the screen has in the text, below the
    /// header. Marks and filters go by it.
    pub fn covered(&self, src: &mut Source, top: Position) -> io::Result<Position> {
        if self.header_rows == 0 || top.lead > 0 {
            return Ok(top);
        }
        self.whole().back(src, top, self.header_rows)
    }

    /// The top of the text when the header covers the rows from a place on.
    pub fn uncovered(&self, src: &mut Source, at: Position) -> io::Result<Position> {
        if self.header_rows == 0 || at.lead > 0 {
            return Ok(at);
        }
        let next = self.whole().page(src, at, self.header_rows)?.next;
        Ok(if next.byte < self.body {
            Position::at(self.body)
        } else if next.byte >= src.len {
            at
        } else {
            next
        })
    }

    /// The header lines, which a filter does not hide.
    fn head(&self, src: &mut Source) -> io::Result<Page> {
        self.rows(
            src,
            Position::at(self.header_start),
            self.header_rows,
            false,
        )
    }

    pub fn place(&self, src: &mut Source, at: usize) -> io::Result<Position> {
        let at = self.visible(src, Position::at(at.max(self.body)))?;
        self.target(src, at)
    }

    /// The same for a line that a command names. Where a filter hides it, the
    /// next line counts, or the row before if the line would be on this page.
    pub fn named(&self, src: &mut Source, page: &Page, at: usize) -> io::Result<Position> {
        let on = page.offsets.first().is_some_and(|&first| first < at) && at < page.next.byte;
        if on && filter::forward(self.opt, src, at)? != at {
            let shown = self.back(src, Position::at(at), 1)?;
            if shown.byte < at {
                return self.target(src, shown);
            }
        }
        self.place(src, at)
    }

    /// The top of a screen that has `at` where -j wants it.
    pub fn target(&self, src: &mut Source, at: Position) -> io::Result<Position> {
        let target = self
            .opt
            .target(self.height.saturating_add(self.header_rows))
            .saturating_sub(self.header_rows);
        if self.header_rows > 0 {
            // Nothing stands between the header and the start of the text.
            return self.back(src, at, target);
        }
        self.back_over(src, at, target)
    }

    /// The row that a byte is in.
    pub fn locate(&self, src: &mut Source, at: usize) -> io::Result<Position> {
        let byte = src.prev(at.saturating_add(1).min(src.len), true)?;
        if byte >= at {
            return Ok(Position::at(at));
        }
        let mut place = Position::at(byte);
        loop {
            let next = Position {
                row: place.row + 1,
                ..place
            };
            if !(byte + 1..=at).contains(&self.start(src, next)?) {
                return Ok(place);
            }
            place = next;
        }
    }

    /// Where the row at a place starts, inside the line that it belongs to.
    pub fn start(&self, src: &mut Source, at: Position) -> io::Result<usize> {
        let end = src.next(at.byte, true)?;
        let text = src.text(at.byte, end)?;
        let number = if self.opt.number { Some(1) } else { None };
        let mut starts = Vec::new();
        self.render(&text, number, at.byte, false, &mut starts)?;
        let row = at.row.checked_sub(1).and_then(|row| starts.get(row));
        Ok(at.byte + row.copied().unwrap_or(0))
    }

    /// The next place that a filter does not hide.
    pub fn visible(&self, src: &mut Source, at: Position) -> io::Result<Position> {
        if at.row > 0 {
            return Ok(at);
        }
        Ok(Position {
            byte: filter::forward(self.opt, src, at.byte)?,
            ..at
        })
    }

    pub fn page(&self, src: &mut Source, top: Position, limit: usize) -> io::Result<Page> {
        self.rows(src, top, limit, true)
    }

    fn rows(
        &self,
        src: &mut Source,
        top: Position,
        limit: usize,
        filtered: bool,
    ) -> io::Result<Page> {
        let mut rows = vec![self.opt.tilde(); top.lead.min(limit)];
        let mut next = Position {
            lead: top.lead.saturating_sub(limit),
            ..top
        };
        // A row without text counts as the line below it.
        let mut offsets = vec![top.byte; rows.len()];
        let mut row_starts = offsets.clone();
        let mut blank = self.opt.squeeze && src.blank_before(top.byte)?;
        // Where the rows of a long line start, and where the last one ends.
        let mut starts = Vec::new();
        let mut below = None;
        let mut n = if self.opt.number {
            src.number(top.byte)?
        } else {
            None
        };
        while next.byte < src.len {
            if filtered && next.row == 0 {
                let shown = filter::forward(self.opt, src, next.byte)?;
                if shown != next.byte {
                    next.byte = shown;
                    if n.is_some() {
                        n = src.number(shown)?
                    }
                    continue;
                }
            }
            if rows.len() >= limit {
                // The blank lines that are left out belong to the last row.
                let end = src.next(next.byte, true)?;
                if self.opt.squeeze && blank && src.text(next.byte, end)?.is_empty() {
                    next.byte = end;
                    n = n.map(|n| n + 1);
                    continue;
                }
                break;
            }
            let end = src.next(next.byte, !self.chop())?;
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
                let header = next.byte < self.body;
                let lines = self.render(&text, number, next.byte, header, &mut starts)?;
                let skip = next.row.min(lines.len() - 1);
                let take = (limit - rows.len()).min(lines.len() - skip);
                let split = skip + take < lines.len();
                offsets.extend(std::iter::repeat_n(next.byte, take));
                let inside = std::iter::once(0).chain(starts.iter().copied());
                row_starts.extend(inside.skip(skip).take(take).map(|at| next.byte + at));
                rows.extend(lines.into_iter().skip(skip).take(take));
                if split {
                    next.row = skip + take;
                    below = starts.get(next.row - 1).map(|at| next.byte + at);
                    break;
                }
                blank = text.is_empty();
            }
            next = Position::at(end);
            n = n.map(|n| n + 1);
        }
        Ok(Page {
            below: below.unwrap_or(next.byte),
            places: std::iter::zip(&offsets, &row_starts)
                .enumerate()
                .map(|(row, (&line, &start))| (row >= top.lead).then_some((line, start)))
                .collect(),
            offsets,
            starts: row_starts,
            rows,
            end: src.eof && next.byte >= src.len && next.lead == 0,
            next,
            short: false,
            lead: top.lead,
            header: 0,
        })
    }

    /// The place `count` rows back, and no further than the start of the text.
    pub fn back(&self, src: &mut Source, pos: Position, count: usize) -> io::Result<Position> {
        let to = self.back_over(src, pos, count)?;
        Ok(Position {
            lead: to.lead.min(pos.lead),
            ..to
        })
    }

    /// The place `count` rows back, with empty rows above the start of the text.
    pub fn back_over(
        &self,
        src: &mut Source,
        mut pos: Position,
        mut count: usize,
    ) -> io::Result<Position> {
        while count > pos.row && pos.byte > self.body {
            count -= pos.row;
            pos.row = 0;
            let end = filter::backward(self.opt, src, pos.byte, self.body)?;
            if end <= self.body {
                // Everything before is hidden.
                break;
            }
            let start = src.prev(end, true)?.max(self.body);
            let text = src.text(start, end)?;
            let number = if self.opt.number {
                src.number(start)?
            } else {
                None
            };
            pos.byte = start;
            if self.opt.squeeze && text.is_empty() && src.blank_before(start)? {
                // Of several blank lines, the first one is shown.
                continue;
            }
            pos.row = self
                .render(&text, number, start, false, &mut Vec::new())?
                .len();
        }
        pos.lead += count.saturating_sub(pos.row);
        pos.row = pos.row.saturating_sub(count);
        Ok(pos)
    }

    /// less(1) `{` and its like: from a bracket in the top line to the one that
    /// closes it, which comes to the bottom row, or from one in the bottom line back
    /// to the one that opens it, which comes to the top.
    pub fn bracket(
        &self,
        src: &mut Source,
        page: &Page,
        [open, close]: [u8; 2],
        forward: bool,
        count: usize,
    ) -> io::Result<Result<(Position, usize), &'static str>> {
        let (top, mut bottom) = page.edges(self.header_rows, self.height);
        if page.rows.len() + 1 == self.header_rows + self.height {
            // Measured: the row below the last line counts as an empty line.
            bottom = Some(src.len)
        }
        let top = top.or((src.len == 0).then_some(0));
        let (line, from, to) = if forward {
            (top, open, close)
        } else {
            (bottom, close, open)
        };
        let Some(start) = line else {
            return Ok(Err(if forward {
                "Nothing in top line"
            } else {
                "Nothing in bottom line"
            }));
        };
        let end = src.next(start, false)?;
        let mut text = src.text(start, end)?;
        let brackets = text.iter().enumerate().filter(|(_, &c)| c == from);
        let Some((at, _)) = brackets.take(count).nth(count - 1) else {
            return Ok(Err(if forward {
                "No bracket in top line"
            } else {
                "No bracket in bottom line"
            }));
        };
        let mut line = (start, end);
        if forward {
            text.drain(..=at);
        } else {
            text.truncate(at);
        }
        let mut depth = 0usize;
        let mut meets = |c: u8| {
            if c == to {
                if depth == 0 {
                    return true;
                }
                depth -= 1;
            } else if c == from {
                depth += 1;
            }
            false
        };
        while !bu_sys::handlers::guard::stopping() {
            if forward {
                if text.iter().any(|&c| meets(c)) {
                    // Measured: the first row of the line comes to the bottom.
                    let row = Position::at(line.0);
                    let to = self.back_over(src, row, self.height.saturating_sub(1))?;
                    return Ok(Ok((to, line.0)));
                }
                line = (line.1, src.next(line.1, false)?);
            } else {
                if text.iter().rev().any(|&c| meets(c)) {
                    return Ok(Ok((Position::at(line.0), line.0)));
                }
                line = (src.prev(line.0, false)?, line.0);
            }
            if line.0 == line.1 {
                break;
            }
            text = src.text(line.0, line.1)?;
        }
        Ok(Err("No matching bracket"))
    }

    /// The columns of the longest line on the page that starts at a place when
    /// every line has one row, as it is with a shift, and of the line below it.
    pub fn widest(&self, src: &mut Source, top: Position) -> io::Result<usize> {
        let mut most = 0;
        let ruler = self.ruler();
        let page = Layout {
            shift: 1,
            height: self.height + 1,
            ..*self
        }
        .frame(src, top)?;
        for &at in &page.offsets {
            let end = src.next(at, true)?;
            let text = src.text(at, end)?;
            most = most.max(ruler.columns(&text, text.len()));
        }
        Ok(most)
    }

    /// The last page, with the last line in the last row also where the text is short.
    pub fn bottom(&self, src: &mut Source) -> io::Result<Position> {
        self.back_over(src, Position::at(src.len), self.height)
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
