//! What is shown of the lines that were found.
use super::{
    color::{Paint, PLAIN},
    matcher::{Captures, Finder},
    options::{Mode, Options},
};
use bu_bytes::{find_byte, find_last_byte};
use std::{
    ops::Range,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

/// A part of the text for -r.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(Vec<u8>),
    Group(usize),
    Name(String),
}

/// The parts of a text with groups such as $1 and ${name}.
pub fn parts(text: &[u8]) -> Vec<Part> {
    let word = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let mut parts = Vec::new();
    let mut plain = Vec::new();
    let mut rest = text;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if b != b'$' {
            plain.push(b);
            continue;
        }
        let name = match rest.first() {
            Some(b'$') => {
                plain.push(b'$');
                rest = &rest[1..];
                continue;
            }
            Some(b'{') => {
                let close = find_byte(rest, b'}');
                let name = close.map(|close| (&rest[1..close], close + 1));
                name.filter(|name| name.0.iter().all(word))
            }
            _ => {
                let end = rest.iter().take_while(|b| word(b)).count();
                Some((&rest[..end], end))
            }
        };
        let name = name.and_then(|(name, end)| Some((std::str::from_utf8(name).ok()?, end)));
        let Some((name, end)) = name.filter(|(name, _)| !name.is_empty()) else {
            plain.push(b);
            continue;
        };
        rest = &rest[end..];
        if !plain.is_empty() {
            parts.push(Part::Text(std::mem::take(&mut plain)));
        }
        parts.push(match name.parse::<usize>() {
            Ok(n) => Part::Group(n),
            Err(_) => Part::Name(name.to_string()),
        });
    }
    if !plain.is_empty() {
        parts.push(Part::Text(plain));
    }
    parts
}

/// Lines of a file, with their ends.
pub struct Lines<'a> {
    pub text: &'a [u8],
    /// The text that they are in, and where they start there.
    pub whole: (&'a [u8], usize),
    /// The number of the first.
    pub number: u64,
    /// Where they start in the file.
    pub offset: u64,
    /// The matches, if they were looked for.
    pub hits: &'a [Range<usize>],
    /// The groups of each, by their places in the text, if -r is there.
    pub groups: &'a [Captures],
    pub is_match: bool,
}

/// What the lines look like.
pub struct Look<'a> {
    pub o: &'a Options,
    pub paint: Option<Paint>,
    /// How many bytes were written for colors, which --stats does not count.
    pub colors: &'a AtomicU64,
    pub path: bool,
    pub heading: bool,
    pub numbers: bool,
    pub column: bool,
    pub replace: Option<Vec<Part>>,
    /// Matches can go over the end of a line.
    pub multiline: bool,
    /// The matches in a line matter.
    pub hits: bool,
    /// They matter for how the line looks.
    pub parts: bool,
    /// What ends a line.
    pub end: u8,
    /// The lines are not those of the file.
    pub made: bool,
    /// It was made from one line, and is one, whatever -r put into it.
    pub joined: bool,
    /// Its end is one that -r put there.
    pub closed: bool,
}

fn number(out: &mut Vec<u8>, mut n: u64) {
    let mut digits = [0; 20];
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[at..]);
}

/// HITS without the first, which end before START. They are in their order.
fn behind(hits: &[Range<usize>], start: usize) -> &[Range<usize>] {
    let first = hits.iter().take_while(|hit| hit.end < start).count();
    &hits[first..]
}

impl Look<'_> {
    fn painted(&self, out: &mut Vec<u8>, style: Option<&Vec<u8>>, put: impl FnOnce(&mut Vec<u8>)) {
        let Some(style) = style else {
            return put(out);
        };
        out.extend_from_slice(style);
        put(out);
        out.extend_from_slice(PLAIN);
        if self.o.stats {
            self.colors.fetch_add((style.len() + PLAIN.len()) as u64, Relaxed);
        }
    }

    pub fn put_path(&self, out: &mut Vec<u8>, path: &[u8]) {
        let style = self.paint.as_ref().map(|paint| &paint.path);
        self.painted(out, style, |out| match self.o.path_separator {
            Some(sep) => {
                let change = |&b: &u8| if b == b'/' { sep } else { b };
                out.extend(path.iter().map(change));
            }
            None => out.extend_from_slice(path),
        });
    }

    /// The line with the path above those of a file.
    pub fn title(&self, out: &mut Vec<u8>, path: &[u8]) {
        self.put_path(out, path);
        match self.o.null {
            true => out.push(0),
            false => self.finish(out, false),
        }
    }

    /// What stands before a line.
    fn prefix(
        &self,
        out: &mut Vec<u8>,
        path: &[u8],
        is_match: bool,
        line: u64,
        column: Option<usize>,
        offset: u64,
    ) {
        let sep = match is_match {
            true => &self.o.field_match,
            false => &self.o.field_context,
        };
        if self.path && !self.heading {
            self.put_path(out, path);
            match self.o.null {
                true => out.push(0),
                false => out.extend_from_slice(sep),
            }
        }
        let paint = self.paint.as_ref();
        if self.numbers {
            self.painted(out, paint.map(|p| &p.line), |out| number(out, line));
            out.extend_from_slice(sep);
        }
        if let Some(column) = column.filter(|_| self.column) {
            self.painted(out, paint.map(|p| &p.column), |out| number(out, column as u64));
            out.extend_from_slice(sep);
        }
        if self.o.offsets {
            self.painted(out, paint.map(|p| &p.column), |out| number(out, offset));
            out.extend_from_slice(sep);
        }
    }

    /// LINE with some of its matches in color, but no more than -M allows. ALL are its matches,
    /// and HITS those in color. With the lines beside it, it has TOTAL matches.
    fn line(
        &self,
        out: &mut Vec<u8>,
        line: &[u8],
        (total, all, hits): (usize, &[Range<usize>], &[Range<usize>]),
        (is_match, trim, closed): (bool, bool, bool),
    ) {
        let ended = line.ends_with(&[self.end]);
        let mut line = &line[..line.len() - usize::from(ended)];
        // The end of the line counts, but not where only one line of many is shown.
        let counts = if self.multiline { !self.o.vimgrep } else { !self.made };
        let mut length = line.len() + usize::from(ended && (counts || closed));
        let returned = ended && !closed && self.o.crlf && line.ends_with(b"\r");
        if returned {
            line = &line[..line.len() - 1];
            length -= usize::from(!counts);
        }
        let mut start = 0;
        if trim {
            start = self.blanks(line);
        }
        let length = length - start;
        let line = &line[start..];
        let clip = |hit: &Range<usize>| {
            hit.start.saturating_sub(start).min(line.len())
                ..hit.end.saturating_sub(start).min(line.len())
        };
        let mut shown = line.len();
        let mut note = String::new();
        if let Some(most) = self.o.width.filter(|&most| length > most) {
            let known = self.parts && !hits.is_empty();
            if !self.o.preview {
                let text = match (known && !self.o.only, is_match) {
                    (true, _) => format!("[Omitted long line with {total} matches]"),
                    (false, true) => "[Omitted long matching line]".to_string(),
                    (false, false) => "[Omitted long context line]".to_string(),
                };
                out.extend_from_slice(text.as_bytes());
                return self.finish(out, false);
            }
            let units = bu_bytes::Charset::Utf8.unit_indices(line);
            shown = units.map(|unit| unit.0).nth(most).unwrap_or(line.len());
            if known {
                // A match can be at the end of the line, where not each match has its own.
                let alone = self.o.only || self.multiline && self.o.vimgrep;
                let end = usize::from(!alone && (!self.made || closed));
                let rest = start + shown..start + line.len() + end;
                let before = |at: usize| all.partition_point(|hit| hit.start < at);
                let more = before(rest.end).saturating_sub(before(rest.start));
                let plural = if more == 1 { "" } else { "es" };
                note = format!(" [... {more} more match{plural}]");
            } else {
                note = " [... omitted end of long line]".to_string();
            }
            shown -= usize::from(line[..shown].ends_with(&[self.end]));
        }
        match self.paint.as_ref().filter(|paint| paint.hit != PLAIN) {
            Some(paint) => {
                let mut at = 0;
                let mut hits = hits.iter().map(clip).peekable();
                while let Some(hit) = hits.next() {
                    let mut hit = hit.start.min(shown)..hit.end.min(shown);
                    // Matches side by side are one piece.
                    while let Some(more) = hits.next_if(|more| more.start == hit.end) {
                        hit.end = more.end.min(shown);
                    }
                    if hit.is_empty() {
                        continue;
                    }
                    out.extend_from_slice(&line[at..hit.start]);
                    self.painted(out, Some(&paint.hit), |out| {
                        out.extend_from_slice(&line[hit.clone()]);
                    });
                    at = hit.end;
                }
                out.extend_from_slice(&line[at..shown]);
            }
            None => out.extend_from_slice(&line[..shown]),
        }
        out.extend_from_slice(note.as_bytes());
        let painted = self.made && !closed
            || !hits.is_empty() && (self.paint.is_some() || self.multiline && self.parts);
        self.finish(out, ended && !returned && !painted && note.is_empty());
    }

    /// What ends a line that is shown, where ENDED says that it has the first part of it.
    pub fn finish(&self, out: &mut Vec<u8>, ended: bool) {
        if self.o.crlf && !ended {
            out.push(b'\r');
        }
        out.push(self.end);
    }

    /// How many blanks --trim takes from the start of LINE.
    fn blanks(&self, line: &[u8]) -> usize {
        let is_blank = |b: &&u8| b.is_ascii_whitespace() && **b != self.end;
        line.iter().take_while(is_blank).count()
    }

    /// Where the first line of TEXT ends, if it has an end.
    fn end_in(&self, text: &[u8]) -> Option<usize> {
        match self.joined {
            true => text.len().checked_sub(1).filter(|&last| text[last] == self.end),
            false => find_byte(text, self.end),
        }
    }

    /// Show LINES of the file at PATH.
    pub fn show(&self, out: &mut Vec<u8>, path: &[u8], lines: &Lines, finder: &Finder) {
        let one = self.end_in(lines.text).is_none_or(|end| end + 1 == lines.text.len());
        let text = lines.text;
        let hits = lines.hits;
        let is_match = lines.is_match;
        if !hits.is_empty() {
            if let Some(parts) = &self.replace {
                return self.show_replaced(out, path, lines, finder, parts);
            }
            if self.o.only || self.o.vimgrep {
                return self.show_each(out, path, lines);
            }
        }
        if one {
            let column = hits.first().map(|hit| hit.start + 1);
            self.prefix(out, path, is_match, lines.number, column, lines.offset);
            return self.line(out, text, (hits.len(), hits, hits), (is_match, self.o.trim, self.closed));
        }
        let mut start = 0;
        let mut row = lines.number;
        let mut mine = Vec::new();
        let mut rest = hits;
        while start < text.len() {
            let end = start + find_byte(&text[start..], self.end).unwrap_or(text.len() - start);
            mine.clear();
            rest = behind(rest, start);
            for hit in rest.iter().take_while(|hit| hit.start <= end) {
                mine.push(hit.start.max(start) - start..hit.end.clamp(start, end) - start);
            }
            let column = hits.first().map(|hit| hit.start + 1);
            self.prefix(out, path, is_match, row, column, lines.offset + start as u64);
            let here = &text[start..text.len().min(end + 1)];
            self.line(out, here, (hits.len(), &mine, &mine), (is_match, self.o.trim, self.closed));
            (start, row) = (end + 1, row + 1);
        }
    }

    /// A line for each match, with the match alone or the line that it starts in.
    fn show_each(&self, out: &mut Vec<u8>, path: &[u8], lines: &Lines) {
        let (text, is_match) = (lines.text, lines.is_match);
        let mut row = lines.number;
        // Where the line starts that ROW is the number of.
        let mut start = 0;
        // Up to here no other line starts.
        let mut seen = 0;
        // The end of that line, and the parts of matches in it.
        let mut end = None;
        let mut here = Vec::new();
        let mut rest = lines.hits;
        for hit in lines.hits {
            let ends = |seen| text.get(seen..hit.start).and_then(|text| find_byte(text, self.end));
            while let Some(next) = ends(seen).filter(|_| !self.joined) {
                (start, row) = (seen + next + 1, row + 1);
                (seen, end) = (start, None);
            }
            seen = seen.max(hit.start);
            // Such a match has no line of its own.
            let none = self.o.only || hit.end == start || hit.end == text.len();
            if self.multiline && hit.is_empty() && none {
                continue;
            }
            if !self.o.only {
                let clip = |hit: &Range<usize>, end: usize| {
                    hit.start.max(start) - start..hit.end.min(end) - start
                };
                let end = *end.get_or_insert_with(|| {
                    let end = self.end_in(&text[start..]);
                    let end = start + end.unwrap_or(text.len() - start);
                    rest = behind(rest, start);
                    let touch = rest.iter().take_while(|hit| hit.start <= end);
                    here = touch.map(|hit| clip(hit, end)).collect();
                    end
                });
                let at = if self.multiline { start } else { hit.start };
                let offset = lines.offset + at as u64;
                self.prefix(out, path, is_match, row, Some(hit.start - start + 1), offset);
                let one = [clip(hit, end)];
                let total = lines.hits.len();
                let line = &text[start..text.len().min(end + 1)];
                let alone = self.multiline || self.paint.is_some();
                let all = if alone { &one } else { &here[..] };
                self.line(out, line, (total, all, &one), (is_match, self.o.trim, self.closed));
                continue;
            }
            let (mut at, mut row, mut start) = (hit.start, row, start);
            loop {
                let end = at + self.end_in(&text[at..hit.end]).unwrap_or(hit.end - at);
                let closed = self.joined && end < hit.end;
                let mut piece = &text[at..end + usize::from(closed)];
                if self.multiline && self.o.crlf && text.get(end) == Some(&b'\n') {
                    piece = piece.strip_suffix(b"\r").unwrap_or(piece);
                }
                if self.multiline && self.o.trim {
                    // The blanks at the start of the line go, and no others.
                    let line = &text[start..at + piece.len()];
                    let blanks = self.blanks(line);
                    piece = &piece[(start + blanks).saturating_sub(at)..];
                }
                if !self.multiline || !piece.is_empty() {
                    let offset = lines.offset + hit.start as u64;
                    let column = if self.multiline { hit.start } else { at - start };
                    self.prefix(out, path, is_match, row, Some(column + 1), offset);
                    let all = 0..piece.len();
                    let one = std::slice::from_ref(&all);
                    // How many more there are is told by their places in the whole line.
                    let all = if self.paint.is_some() { one } else { lines.hits };
                    let trim = self.o.trim && !self.multiline;
                    self.line(out, piece, (1, all, one), (is_match, trim, closed));
                }
                if end + 1 >= hit.end {
                    break;
                }
                (at, start, row) = (end + 1, end + 1, row + 1);
            }
        }
    }

    fn show_replaced(
        &self,
        out: &mut Vec<u8>,
        path: &[u8],
        lines: &Lines,
        finder: &Finder,
        parts: &[Part],
    ) {
        let whole = lines.text;
        // Where a match can go over the end of a line, it can also ask for what is around it.
        let (around, base) = match self.multiline {
            true => lines.whole,
            false => (whole.strip_suffix(&[self.end]).unwrap_or(whole), 0),
        };
        let mut text = Vec::new();
        let mut hits = Vec::new();
        let mut at = 0;
        for (hit, groups) in lines.hits.iter().zip(lines.groups) {
            text.extend_from_slice(&whole[at..hit.start]);
            let start = text.len();
            for part in parts {
                let group = match part {
                    Part::Text(plain) => {
                        text.extend_from_slice(plain);
                        continue;
                    }
                    Part::Group(0) => Some(base + hit.start..base + hit.end),
                    Part::Group(n) => groups.get(*n).cloned().flatten(),
                    Part::Name(name) => {
                        let n = finder.group(name);
                        n.and_then(|n| groups.get(n).cloned().flatten())
                    }
                };
                if let Some(group) = group {
                    text.extend_from_slice(&around[group]);
                }
            }
            hits.push(start..text.len());
            at = hit.end;
        }
        text.extend_from_slice(&whole[at.min(whole.len())..]);
        if text.is_empty() && self.multiline {
            return;
        }
        let ended = whole.ends_with(&[self.end]);
        let joined = !self.multiline;
        let old = match () {
            _ if !joined || !ended => 0,
            _ if self.o.crlf && whole.ends_with(b"\r\n") && at + 1 < whole.len() => 2,
            _ => 1,
        };
        // An end that is made takes the place of the old one.
        let closed = joined && text[..text.len() - old].ends_with(&[self.end]);
        if closed {
            text.truncate(text.len() - old);
        }
        let shown = Lines {
            text: &text,
            hits: &hits,
            ..*lines
        };
        let plain = Look {
            o: self.o,
            paint: self.paint.clone(),
            replace: None,
            made: true,
            joined,
            closed,
            ..*self
        };
        plain.show(out, path, &shown, finder);
    }
}

/// Text for JSON, as such or in Base64.
fn json_text(out: &mut Vec<u8>, bytes: &[u8]) {
    let Ok(text) = std::str::from_utf8(bytes) else {
        out.extend_from_slice(b"{\"bytes\":\"");
        const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        for three in bytes.chunks(3) {
            let mut n = 0;
            for i in 0..3 {
                n = n << 8 | u32::from(*three.get(i).unwrap_or(&0));
            }
            for i in 0..4 {
                out.push(match i <= three.len() {
                    true => DIGITS[(n >> (18 - 6 * i) & 63) as usize],
                    false => b'=',
                });
            }
        }
        out.extend_from_slice(b"\"}");
        return;
    };
    out.extend_from_slice(b"{\"text\":\"");
    let mut plain = 0;
    for (i, b) in text.bytes().enumerate() {
        let escape = match b {
            b'"' => "\\\"".to_string(),
            b'\\' => "\\\\".to_string(),
            b'\n' => "\\n".to_string(),
            b'\r' => "\\r".to_string(),
            b'\t' => "\\t".to_string(),
            8 => "\\b".to_string(),
            12 => "\\f".to_string(),
            0..=31 => format!("\\u{b:04x}"),
            _ => continue,
        };
        out.extend_from_slice(&bytes[plain..i]);
        out.extend_from_slice(escape.as_bytes());
        plain = i + 1;
    }
    out.extend_from_slice(&bytes[plain..]);
    out.extend_from_slice(b"\"}");
}

/// The message that a file has a match.
pub fn json_begin(out: &mut Vec<u8>, path: &[u8]) {
    out.extend_from_slice(b"{\"type\":\"begin\",\"data\":{\"path\":");
    json_text(out, path);
    out.extend_from_slice(b"}}\n");
}

/// The message about LINES. It has their number unless NUMBERED says no.
pub fn json_lines(out: &mut Vec<u8>, path: &[u8], lines: &Lines, numbered: bool) {
    let kind = if lines.is_match { "match" } else { "context" };
    out.extend_from_slice(format!("{{\"type\":\"{kind}\",\"data\":{{\"path\":").as_bytes());
    json_text(out, path);
    out.extend_from_slice(b",\"lines\":");
    json_text(out, lines.text);
    let number = if numbered { lines.number.to_string() } else { "null".into() };
    let offset = lines.offset;
    let middle = format!(",\"line_number\":{number},\"absolute_offset\":{offset},\"submatches\":[");
    out.extend_from_slice(middle.as_bytes());
    for (i, hit) in lines.hits.iter().enumerate() {
        out.extend_from_slice(if i > 0 { b",{\"match\":" } else { b"{\"match\":" });
        json_text(out, &lines.text[hit.clone()]);
        let ends = format!(",\"start\":{},\"end\":{}}}", hit.start, hit.end);
        out.extend_from_slice(ends.as_bytes());
    }
    out.extend_from_slice(b"]}}\n");
}

/// What was counted.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub nanos: u128,
    pub searches: u64,
    pub with: u64,
    pub searched: u64,
    pub printed: u64,
    pub lines: u64,
    pub hits: u64,
}

fn seconds(nanos: u128) -> (u128, u128, String) {
    let whole = nanos / 1_000_000_000;
    let rest = nanos % 1_000_000_000;
    (whole, rest, format!("{whole}.{:06}s", rest / 1000))
}

impl Stats {
    pub fn add(&mut self, more: &Self) {
        self.nanos += more.nanos;
        self.searches += more.searches;
        self.with += more.with;
        self.searched += more.searched;
        self.printed += more.printed;
        self.lines += more.lines;
        self.hits += more.hits;
    }

    pub fn json_end(&self, out: &mut Vec<u8>, path: &[u8], binary: Option<u64>) {
        out.extend_from_slice(b"{\"type\":\"end\",\"data\":{\"path\":");
        json_text(out, path);
        let binary = binary.map_or("null".to_string(), |at| at.to_string());
        let (secs, nanos, human) = seconds(self.nanos);
        let text = format!(
            ",\"binary_offset\":{binary},\"stats\":{{\"elapsed\":{{\"secs\":{secs},\
             \"nanos\":{nanos},\"human\":\"{human}\"}},\"searches\":{},\"searches_with_match\":{},\
             \"bytes_searched\":{},\"bytes_printed\":{},\"matched_lines\":{},\"matches\":{}}}}}}}\n",
            self.searches, self.with, self.searched, self.printed, self.lines, self.hits
        );
        out.extend_from_slice(text.as_bytes());
    }

    pub fn json_summary(&self, total: u128) -> String {
        let all = seconds(total);
        let own = seconds(self.nanos);
        let time = |t: (u128, u128, String)| {
            format!("{{\"human\":\"{}\",\"nanos\":{},\"secs\":{}}}", t.2, t.1, t.0)
        };
        format!(
            "{{\"data\":{{\"elapsed_total\":{},\"stats\":{{\"bytes_printed\":{},\
             \"bytes_searched\":{},\"elapsed\":{},\"matched_lines\":{},\"matches\":{},\
             \"searches\":{},\"searches_with_match\":{}}}}},\"type\":\"summary\"}}\n",
            time(all),
            self.printed,
            self.searched,
            time(own),
            self.lines,
            self.hits,
            self.searches,
            self.with
        )
    }

    pub fn text(&self, total: u128) -> String {
        let time = |nanos: u128| {
            let (whole, rest, _) = seconds(nanos);
            format!("{whole}.{:06}", rest / 1000)
        };
        format!(
            "\n{} matches\n{} matched lines\n{} files contained matches\n{} files searched\n\
             {} bytes printed\n{} bytes searched\n{} seconds spent searching\n{} seconds\n",
            self.hits,
            self.lines,
            self.with,
            self.searches,
            self.printed,
            self.searched,
            time(self.nanos),
            time(total)
        )
    }
}

/// Whether the mode shows lines.
pub fn shows_lines(mode: Mode) -> bool {
    matches!(mode, Mode::Standard | Mode::Json)
}

/// Where the line starts that ends before AT, and whether there is one after FLOOR.
pub fn line_before(text: &[u8], at: usize, floor: usize, end: u8) -> Option<usize> {
    if at <= floor {
        return None;
    }
    let before = &text[floor..at - 1];
    Some(find_last_byte(before, end).map_or(floor, |i| floor + i + 1))
}
