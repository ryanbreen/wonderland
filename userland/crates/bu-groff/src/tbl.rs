//! tbl(1): turn the tables of a document into requests that the formatter carries out.
//!
//! The formatter measures every entry and settles where the columns are. Its names for
//! this begin with `tbl*`: `w` is a column's width, `W` and `P` what its numbers need
//! before and after the point, `A` its widest entry of kind `a`, `c` and `e` where it
//! starts and ends, `r` where a row starts, `v` where a line down starts, and `y` where
//! lines down can end now.
use crate::{
    filters::{Context, Document},
    source,
};
use bu_opt::{Arg::*, Spec};
use bu_roff::{
    tables::{self, is_rule, Boxed, Cell, Format, Key, Options, Part, Table, MOST},
    Reach,
};
use std::{ffi::OsString, fmt::Write as _, io::Write, process::ExitCode, rc::Rc};

/// Characters that can stand around an argument, and mean nothing in it.
const AROUND: &str = "'\"@~^`!|;_\u{2}\u{3}\u{5}\u{6}";

#[derive(Clone, Debug, PartialEq)]
enum Content {
    Empty,
    Text(String),
    /// A line, or two, that meets its neighbors.
    Rule(bool),
    /// One that is as wide as the column's text.
    Short(bool),
    Repeat(String),
    /// A text block and its line in the file.
    Block(usize, String),
    /// The entry above goes on.
    Above,
}

#[derive(Clone, Debug)]
struct Entry {
    content: Content,
    span: usize,
    key: Rc<Key>,
    /// The row where it starts.
    top: usize,
}

struct Row {
    /// What starts in each column. None is covered by an entry at its left.
    entries: Vec<Option<Entry>>,
    bars: Vec<u8>,
}

enum Piece {
    Row(Row),
    Rule(bool),
    Request(String),
}

/// Two characters that do not occur in a text.
fn around(text: &str) -> Option<(char, char)> {
    let mut free = AROUND.chars().filter(|c| !text.contains(*c));
    Some((free.next()?, free.next()?))
}

/// The width of a text, as part of an expression.
fn wide(text: &str) -> String {
    match around(text) {
        Some((q, _)) => format!("\\w{q}{text}{q}"),
        None => "0".into(),
    }
}

/// Where the units of a number end in the text of an entry.
fn units(text: &str, options: &Options) -> Option<usize> {
    let mut skip = None;
    let mut before = false;
    let mut point = None;
    let mut last = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        // An equation is no number.
        if let Some(end) = skip {
            if c == end {
                skip = None;
            }
            continue;
        }
        match c {
            _ if options.delimiters.is_some_and(|(start, _)| start == c) => {
                skip = options.delimiters.map(|(_, end)| end);
            }
            '\\' => match chars.next() {
                Some((_, '&')) => return Some(at),
                Some(_) => (),
                None => break,
            },
            c if c.is_ascii_digit() => {
                last = Some(at + 1);
                before = true;
                continue;
            }
            c if c == options.point => {
                let after = chars.peek().is_some_and(|(_, c)| c.is_ascii_digit());
                if before || after {
                    point = Some(at);
                }
            }
            _ => (),
        }
        before = false;
    }
    point.or(last)
}

struct Tables {
    out: String,
    count: usize,
    options: Options,
    formats: Vec<Rc<Format>>,
    reach: Reach,
    /// The table is too much for a stranger's page.
    spent: bool,
}

impl Tables {
    fn line(&mut self, line: &str) {
        if self.pay() {
            self.out.push_str(line);
            self.out.push('\n');
        }
    }

    fn pay(&mut self) -> bool {
        self.spent |= !self.reach.pay(0);
        !self.spent
    }

    fn keys(&self, column: usize) -> impl Iterator<Item = &Rc<Key>> {
        self.formats.iter().filter_map(move |f| f.keys.get(column))
    }

    /// Give every entry its place.
    fn pieces(&mut self, parts: Vec<Part>, problems: &mut Vec<(usize, String)>) -> Vec<Piece> {
        let mut pieces: Vec<Piece> = Vec::with_capacity(parts.len());
        // The entries that are open above the next row, by column.
        let mut open: Vec<Option<(usize, usize)>> = vec![None; self.count];
        let mut first = true;
        let left = Rc::new(Key {
            kind: 'l',
            ..Key::default()
        });
        for part in parts {
            if !self.pay() {
                break;
            }
            let (format, cells, line) = match part {
                Part::Rule(double) => {
                    pieces.push(Piece::Rule(double));
                    continue;
                }
                Part::Request(line) => {
                    pieces.push(Piece::Request(line));
                    continue;
                }
                Part::Row(format, cells, line) => (format, cells, line),
            };
            let number = pieces.len();
            let mut cells = cells.into_iter();
            let mut entries: Vec<Option<Entry>> = Vec::with_capacity(self.count);
            let mut last = None;
            for column in 0..self.count {
                let key = format.keys.get(column).unwrap_or(&left).clone();
                if let (true, Some(last)) = (key.kind == 's', last) {
                    // Its data, if any, have no place.
                    if let Some(Some(entry)) = entries.get_mut::<usize>(last) {
                        entry.span += 1;
                    }
                    entries.push(None);
                    continue;
                }
                let content = match cells.next() {
                    _ if key.kind == '^' => Content::Above,
                    _ if is_rule(key.kind) => Content::Rule(key.kind == '='),
                    None => Content::Empty,
                    Some(Cell::Text(line, source)) => {
                        if key.kind == 'n' {
                            problems.push((line, "can't have numeric text block".into()));
                        }
                        Content::Block(line, source)
                    }
                    Some(Cell::Source(text)) => self.content(&text),
                };
                let mut top = number;
                let content = match content {
                    Content::Above => match open.get(column) {
                        Some(Some((above, _))) => {
                            top = *above;
                            Content::Above
                        }
                        _ if first => {
                            problems
                                .push((line, "first row cannot contain a vertical span".into()));
                            Content::Empty
                        }
                        _ => {
                            problems.push((line, "impossible vertical span".into()));
                            Content::Empty
                        }
                    },
                    content => content,
                };
                last = Some(column);
                entries.push(Some(Entry {
                    content,
                    span: 1,
                    key,
                    top,
                }));
            }
            let excess = cells.filter(|c| !matches!(c, Cell::Source(text) if text.is_empty()));
            for cell in excess {
                if let Cell::Source(text) = cell {
                    problems.push((line, format!("excess table entry '{text}' discarded")));
                }
            }
            for (column, entry) in entries.iter().enumerate() {
                open[column] = entry.as_ref().map(|e| (e.top, e.span));
            }
            // Lines alone are one line, and no row.
            let rule = |double: bool| {
                let all = |e: &Entry| e.content == Content::Rule(double);
                entries.iter().flatten().all(all)
            };
            if let Some(double) = [false, true].into_iter().find(|d| rule(*d)) {
                pieces.push(Piece::Rule(double));
                first = false;
                continue;
            }
            let mut bars = format.bars.clone();
            // A shorter format has its last line where its columns end.
            bars.resize(self.count + 1, 0);
            pieces.push(Piece::Row(Row { entries, bars }));
            first = false;
        }
        pieces
    }

    fn content(&self, text: &str) -> Content {
        let text = if self.options.no_spaces {
            text.trim_matches(' ')
        } else {
            text
        };
        match text {
            "" => Content::Empty,
            "_" | "=" => Content::Rule(text == "="),
            "\\_" | "\\=" => Content::Short(text == "\\="),
            "\\^" => Content::Above,
            _ => match text.strip_prefix("\\R") {
                Some(repeated) => Content::Repeat(repeated.into()),
                None => Content::Text(text.into()),
            },
        }
    }

    /// The text of an entry in its font and size, and back to those of the row.
    fn dressed(key: &Key, text: &str) -> String {
        let mut dressed = String::new();
        if let Some(font) = &key.font {
            let _ = write!(dressed, "\\f[{font}]");
        }
        if let Some(size) = &key.size {
            let _ = write!(dressed, "\\s[{size}]");
        }
        dressed + text + "\\*[tbl*0]"
    }

    /// Write one table.
    fn table(
        &mut self,
        parts: Vec<Part>,
        line: usize,
        name: &str,
        problems: &mut Vec<(usize, String)>,
    ) {
        let pieces = self.pieces(parts, problems);
        let count = self.count;
        self.line(".br\n.nr tbl*a 2p\n.if n .nr tbl*a 1v\n.nr tbl*l .25m\n.if n .nr tbl*l 0");
        // All of it is set in an environment of its own, so that nothing stays changed.
        self.line(".ds tbl*e \\n[.ev]\n.ev tbl*1\n.evc \\*[tbl*e]\n.nf\n.nr tbl*n 1n");
        self.remember();
        self.widths(&pieces);
        let plain = |entry: &Entry| match &entry.content {
            Content::Text(text) if !entry.key.ignored => Some(Self::dressed(&entry.key, text)),
            _ => None,
        };
        // What the entries need that are in one column.
        for (column, entry) in entries(&pieces) {
            let Some(text) = plain(entry) else { continue };
            let span = entry.span;
            if span > 1 && !matches!(entry.key.kind, 'n' | 'a') {
                continue;
            }
            let split = match (&entry.content, entry.key.kind) {
                (Content::Text(text), 'n') => {
                    units(text, &self.options).map(|at| text.split_at(at))
                }
                _ => None,
            };
            if let Some((whole, part)) = split {
                for (letter, piece) in [('W', whole), ('P', part)] {
                    let wide = wide(&Self::dressed(&entry.key, piece));
                    let name = format!("tbl*{letter}{column},{span}");
                    self.line(&format!(".nr {name} \\n[{name}]>?{wide}"));
                }
                continue;
            }
            let name = match entry.key.kind {
                'a' => format!("tbl*A{column},{span}"),
                _ if span > 1 => continue,
                _ => format!("tbl*w{column}"),
            };
            self.line(&format!(".nr {name} \\n[{name}]>?{}", wide(&text)));
        }
        for column in 0..count {
            self.line(&format!(".nr tbl*w{column} \\n[tbl*w{column}]>?1"));
        }
        // What the numbers and the letters of the same columns need together.
        let groups: std::collections::BTreeSet<(usize, usize, bool)> = entries(&pieces)
            .filter(|(_, e)| matches!(e.key.kind, 'n' | 'a') && !e.key.ignored)
            .map(|(c, e)| (e.span, c, e.key.kind == 'n'))
            .collect();
        for (span, column, numbers) in groups {
            let need = match numbers {
                true => format!("\\n[tbl*W{column},{span}]+\\n[tbl*P{column},{span}]"),
                false => format!("\\n[tbl*A{column},{span}]+(2n*(\\n[tbl*A{column},{span}]>0))"),
            };
            match span {
                1 => self.line(&format!(".nr tbl*w{column} \\n[tbl*w{column}]>?({need})")),
                _ => self.spread(column, span, &format!("({need})")),
            }
        }
        // Then what those need that cover several.
        for (column, entry) in entries(&pieces).filter(|(_, e)| e.span > 1) {
            let split = match &entry.content {
                Content::Text(text) => units(text, &self.options).is_some(),
                _ => false,
            };
            if matches!((entry.key.kind, split), ('a', _) | ('n', true)) {
                continue;
            }
            if let Some(text) = plain(entry) {
                self.spread(column, entry.span, &wide(&text));
            }
        }
        let expands: Vec<bool> = (0..count).map(|c| self.keys(c).any(|k| k.expand)).collect();
        let grows =
            |column: usize, entry: &Entry| expands[column..column + entry.span].contains(&true);
        self.blocks(&pieces, |column, entry| !grows(column, entry));
        self.equalize();
        self.expand(&expands, line, name);
        self.blocks(&pieces, grows);
        self.places();
        self.draw(&pieces);
        self.line(".ev\n.nr TW \\n[tbl*z]-\\n[tbl*L]");
        for (row, piece) in pieces.iter().enumerate() {
            if let Piece::Row(cells) = piece {
                for (column, entry) in cells.entries.iter().enumerate() {
                    if matches!(
                        entry,
                        Some(Entry {
                            content: Content::Block(..),
                            ..
                        })
                    ) {
                        self.line(&format!(".rm tbl*d{row},{column}"));
                    }
                }
            }
        }
    }

    /// Keep the fonts, size, and colors that every entry begins with.
    fn remember(&mut self) {
        self.line(".ds tbl*0 \\f[\\n[.f]]\\s[\\n[.ps]u]\\m[\\n[.m]]\\M[\\n[.M]]");
    }

    /// Begin with the widths that the formats ask for.
    fn widths(&mut self, pieces: &[Piece]) {
        let spans: std::collections::BTreeSet<(usize, usize)> = entries(pieces)
            .filter(|(_, e)| matches!(e.key.kind, 'n' | 'a'))
            .map(|(c, e)| (c, e.span))
            .collect();
        for (column, span) in spans {
            for letter in ["W", "P", "A"] {
                self.line(&format!(".nr tbl*{letter}{column},{span} 0"));
            }
        }
        for column in 0..self.count {
            self.line(&format!(".nr tbl*w{column} 0"));
            let least: Vec<String> = self.keys(column).filter_map(|k| k.least.clone()).collect();
            for expression in least {
                // An expression without a unit is in ens.
                self.line(&format!(
                    ".nr tbl*w{column} \\n[tbl*w{column}]>?(n;{expression})"
                ));
            }
        }
    }

    /// The gap after a column, in ens.
    fn gap(&self, column: usize) -> i64 {
        self.keys(column)
            .filter_map(|k| k.separation)
            .max()
            .unwrap_or(3)
    }

    /// Whether there is a line at the left or right edge, with its space.
    fn edge(&self, at_end: bool) -> bool {
        self.options.boxed != Boxed::No
            || self.formats.iter().any(|f| match at_end {
                true => f.keys.len() == self.count && f.bars.last().is_some_and(|b| *b > 0),
                false => f.bars.first().is_some_and(|b| *b > 0),
            })
    }

    /// Make columns wider together, for an entry that covers them.
    fn spread(&mut self, column: usize, span: usize, width: &str) {
        let all = column..column + span;
        let own: Vec<String> = all.clone().map(|c| format!("\\n[tbl*w{c}]")).collect();
        let gaps: i64 = all.clone().take(span - 1).map(|c| self.gap(c)).sum();
        self.line(&format!(
            ".nr tbl*t {width}-({}+({gaps}*\\n[tbl*n]))/{span}>?0",
            own.join("+")
        ));
        for column in all {
            self.line(&format!(".nr tbl*w{column} +\\n[tbl*t]"));
        }
    }

    /// Fill text blocks into diversions.
    fn blocks(&mut self, pieces: &[Piece], which: impl Fn(usize, &Entry) -> bool) {
        let mut spread = Vec::new();
        for (row, piece) in pieces.iter().enumerate() {
            let Piece::Row(cells) = piece else { continue };
            for (column, entry) in cells.entries.iter().enumerate() {
                let Some(entry) = entry.as_ref().filter(|e| which(column, e)) else {
                    continue;
                };
                let Content::Block(line, source) = &entry.content else {
                    continue;
                };
                let all = column..column + entry.span;
                let given = all
                    .clone()
                    .any(|c| self.keys(c).any(|k| k.least.is_some() || k.expand));
                let own: Vec<String> = all.clone().map(|c| format!("\\n[tbl*w{c}]")).collect();
                let gaps: i64 = all.clone().take(entry.span - 1).map(|c| self.gap(c)).sum();
                self.line(&format!(".nr tbl*t {}+({gaps}*\\n[tbl*n])", own.join("+")));
                if !given {
                    // Its share of the line.
                    let (span, count) = (entry.span, self.count + 1);
                    self.line(&format!(".nr tbl*t \\n[tbl*t]>?(\\n[.l]*{span}/{count})"));
                }
                let place = format!("{row},{column}");
                self.line(&format!(
                    ".di tbl*d{place}\n.ev tbl*2\n.evc \\*[tbl*e]\n.in 0\n.ll \\n[tbl*t]u\n.fi"
                ));
                self.style(&entry.key);
                if let Some(before) = &entry.key.before {
                    self.line(&format!(".{before}"));
                }
                self.line(&format!(".lf {line}"));
                self.out.push_str(source);
                self.line(".br\n.ev\n.di");
                self.line(&format!(
                    ".nr tbl*h{place} \\n[dn]\n.nr tbl*x{place} \\n[dl]"
                ));
                if entry.key.ignored {
                    continue;
                }
                if entry.span == 1 {
                    self.line(&format!(".nr tbl*w{column} \\n[tbl*w{column}]>?\\n[dl]"));
                } else {
                    spread.push((column, entry.span, format!("\\n[tbl*x{place}]")));
                }
            }
        }
        for (column, span, width) in spread {
            self.spread(column, span, &width);
        }
    }

    /// Take over the font, the size, and the distance of lines from a format.
    fn style(&mut self, key: &Key) {
        for (request, value) in [("ft", &key.font), ("ps", &key.size), ("vs", &key.spacing)] {
            if let Some(value) = value {
                self.line(&format!(".{request} {value}"));
            }
        }
    }

    /// Give the columns that ask for it the same width.
    fn equalize(&mut self) {
        let equal: Vec<usize> = (0..self.count)
            .filter(|c| self.keys(*c).any(|k| k.equal))
            .collect();
        if equal.is_empty() {
            return;
        }
        let all: Vec<String> = equal.iter().map(|c| format!("\\n[tbl*w{c}]")).collect();
        self.line(&format!(".nr tbl*t {}", all.join(">?")));
        for column in equal {
            self.line(&format!(".nr tbl*w{column} \\n[tbl*t]"));
        }
    }

    /// Settle the gaps, and fill the line when that is asked for.
    fn expand(&mut self, expands: &[bool], line: usize, name: &str) {
        let count = self.count;
        let own: Vec<String> = (0..count).map(|c| format!("\\n[tbl*w{c}]")).collect();
        let gaps: i64 = (0..count - 1).map(|c| self.gap(c)).sum();
        let edges = i64::from(self.edge(false)) + i64::from(self.edge(true));
        let all = gaps + edges;
        self.line(&format!(".nr tbl*t (\\n[.l]-\\n[.i])-({})", own.join("+")));
        let warn = !self.options.no_warnings;
        if warn {
            let what = "warning: table wider than line length minus indentation";
            self.line(&format!(
                ".if (\\n[tbl*t]-({all}*\\n[tbl*n])<0) .tm tbl:{name}:{line}: {what}"
            ));
        }
        self.line(".nr tbl*g \\n[tbl*n]");
        let growing = expands.iter().filter(|x| **x).count();
        if growing > 0 {
            self.line(&format!(
                ".nr tbl*t (\\n[tbl*t]-({all}*\\n[tbl*n])>?0)/{growing}"
            ));
            for (column, _) in expands.iter().enumerate().filter(|(_, x)| **x) {
                self.line(&format!(".nr tbl*w{column} +\\n[tbl*t]"));
            }
        } else if self.options.expand && all > 0 {
            self.line(&format!(".nr tbl*g (\\n[tbl*t]/{all})>?0"));
        }
    }

    /// Settle where each column starts and ends.
    fn places(&mut self) {
        let before = if self.edge(false) { "+\\n[tbl*n]" } else { "" };
        let after = if self.edge(true) { "+\\n[tbl*n]" } else { "" };
        for pass in 0..=usize::from(self.options.center) {
            match pass {
                0 => self.line(".nr tbl*L 0"),
                // The width is known now.
                _ => self.line(".nr tbl*L (\\n[.l]-\\n[.i]-\\n[tbl*z]/2)>?0"),
            }
            let mut start = format!("\\n[tbl*L]{before}");
            for column in 0..self.count {
                self.line(&format!(".nr tbl*c{column} {start}"));
                if let Some(before) = column.checked_sub(1) {
                    self.line(&format!(
                        ".nr tbl*m{column} \\n[tbl*e{before}]+\\n[tbl*c{column}]/2"
                    ));
                }
                self.line(&format!(
                    ".nr tbl*e{column} \\n[tbl*c{column}]+\\n[tbl*w{column}]"
                ));
                start = format!("\\n[tbl*e{column}]+({}*\\n[tbl*g])", self.gap(column));
            }
            self.line(&format!(".nr tbl*z \\n[tbl*e{}]{after}", self.count - 1));
        }
    }

    /// Where the lines before a column are, or after the last one.
    fn bars(&self, column: usize, bars: u8) -> Vec<String> {
        let middle = if column == 0 {
            "\\n[tbl*L]u".to_owned()
        } else if column == self.count {
            "\\n[tbl*z]u".to_owned()
        } else {
            format!("\\n[tbl*m{column}]u")
        };
        match bars {
            0 => vec![],
            1 => vec![middle],
            _ => vec![format!("({middle}-1p)"), format!("({middle}+1p)")],
        }
    }

    /// The lines before the columns of a row, with those of the options.
    fn all_bars(&self, row: &Row) -> Vec<u8> {
        let mut bars = row.bars.clone();
        if self.options.all {
            for bar in &mut bars[1..self.count] {
                *bar = (*bar).max(1);
            }
        }
        for (column, entry) in row.entries.iter().enumerate() {
            if entry.is_none()
                && !row.entries[..column]
                    .iter()
                    .rev()
                    .find_map(|e| e.as_ref())
                    .is_some_and(|e| matches!(e.content, Content::Rule(_)))
            {
                // Text covers the lines between its columns.
                bars[column] = 0;
            }
        }
        if self.options.boxed != Boxed::No {
            (bars[0], bars[self.count]) = (1, 1);
        }
        bars
    }

    /// Draw something that does not move on.
    fn aside(&mut self, what: &str) {
        // Up first, so that the line stays on this page.
        self.line(".vpt 0\n.nr tbl*o \\n[.d]\n.sp -1");
        self.line(what);
        self.line(".sp |\\n[tbl*o]u\n.vpt 1");
    }

    /// Draw a line across at the current place.
    fn across(&mut self, from: &str, to: &str) {
        self.aside(&format!(
            "\\h'|{from}'\\v'(\\n[tbl*y]u-\\n[.d]u-1v)'\\D'l ({to}-{from}) 0'"
        ));
    }

    /// Go on by the height of a line across.
    fn advance(&mut self) {
        self.line(".sp \\n[tbl*a]u\n.nr tbl*y \\n[.d]+\\n[tbl*l]");
    }

    /// Draw the lines down that go on until here. A page can end before the table, so
    /// this is a macro, which T# is for.
    fn down(&mut self, open: &[u8]) {
        let mut body = String::new();
        let mut starts = String::new();
        for (column, bars) in open.iter().enumerate().filter(|(_, b)| **b > 0) {
            for x in self.bars(column, *bars) {
                let _ = writeln!(
                    body,
                    ".sp -1\n\\h'|{x}'\\v'(\\n[tbl*y]u-\\n[.d]u-1v)'\\D'l 0 (\\n[tbl*v{column}]u-\\n[tbl*y]u)'\n\
                     .sp |\\n[tbl*o]u"
                );
            }
            let _ = writeln!(starts, ".nr tbl*v{column} \\n[tbl*y]");
        }
        let mut out = String::from(".de T#\n.vpt 0\n.nr tbl*o \\\\n[.d]\n");
        out.push_str(&body.replace('\\', "\\\\"));
        out.push_str(".vpt 1\n..\n.de tbl*s\n");
        out.push_str(&starts.replace('\\', "\\\\"));
        out.push_str("..\n");
        self.out.push_str(&out);
    }

    fn draw(&mut self, pieces: &[Piece]) {
        let count = self.count;
        let boxed = self.options.boxed;
        // A line that does not fit begins a page, after the lines down to here.
        self.line(
            ".de tbl*p\n.T#\n.ne \\\\n[tbl*h]u\n.nr tbl*y \\\\n[.d]+\\\\n[tbl*l]\n.tbl*s\n..\n\
             .ne 2v\n.mk #T\n.nr T. 0\n.nr tbl*y \\n[.d]+\\n[tbl*l]",
        );
        let (left, right) = ("\\n[tbl*L]u", "\\n[tbl*z]u");
        let thick = self
            .options
            .thickness
            .clone()
            .filter(|t| t.parse::<f64>().is_ok());
        if let Some(points) = &thick {
            self.aside(&format!("\\D't {points}p'"));
        }
        // The lines down that are open, of which none is of a double box's outer one.
        let mut open = vec![0; count + 1];
        if boxed == Boxed::Double {
            self.advance();
            self.across(left, right);
            self.line(".nr tbl*V \\n[tbl*y]\n.nr tbl*L +2p\n.nr tbl*z -2p");
        }
        // In a double box the inner lines are the edges.
        if boxed != Boxed::No {
            self.advance();
            self.across(left, right);
            (open[0], open[count]) = (1, 1);
            self.line(&format!(
                ".nr tbl*v0 \\n[tbl*y]\n.nr tbl*v{count} \\n[tbl*y]"
            ));
        }
        self.down(&open);
        let least = |bars: &[u8]| -> (bool, bool) { (bars[0] > 1, bars[count] > 1) };
        let mut doubled = (false, false);
        for piece in pieces {
            if let Piece::Row(row) = piece {
                let (l, r) = least(&row.bars);
                doubled = (doubled.0 || l, doubled.1 || r);
            }
        }
        if boxed != Boxed::No {
            doubled = (false, false);
        }
        let left = if doubled.0 { "(\\n[tbl*L]u-1p)" } else { left };
        let right = if doubled.1 { "(\\n[tbl*z]u+1p)" } else { right };
        for (at, piece) in pieces.iter().enumerate() {
            let next = pieces[at + 1..].iter().find_map(|p| match p {
                Piece::Row(row) => Some(row),
                _ => None,
            });
            match piece {
                Piece::Request(line) => {
                    self.line(line);
                    self.line(".nr tbl*a 2p\n.if n .nr tbl*a 1v");
                }
                Piece::Rule(double) => self.rule(*double, next, (left, right)),
                Piece::Row(row) => {
                    let bars = self.all_bars(row);
                    if bars != open {
                        self.change(&mut open, &bars);
                    }
                    self.row(at, row, next, (left, right), pieces);
                    let more = pieces[at + 1..]
                        .iter()
                        .find(|p| !matches!(p, Piece::Request(_)));
                    if self.options.all && matches!(more, Some(Piece::Row(_))) {
                        self.rule(false, next, (left, right));
                    }
                }
            }
        }
        self.line(".nr T. 1");
        if boxed != Boxed::No {
            self.line(".nr tbl*y +\\n[tbl*a]");
            if self.options.boxed != Boxed::No {
                // The last line takes no room, for the text after it has enough.
                self.across(left, right);
            }
        }
        self.line(".T#");
        if boxed == Boxed::Double {
            self.line(".nr tbl*L -2p\n.nr tbl*z +2p\n.nr tbl*y +\\n[tbl*a]");
            self.across(left, right);
            self.line(".nr tbl*v0 \\n[tbl*V]\n.nr tbl*v1 \\n[tbl*V]");
            for x in [left, right] {
                self.aside(&format!(
                    "\\h'|{x}'\\v'(\\n[tbl*y]u-\\n[.d]u-1v)'\\D'l 0 (\\n[tbl*V]u-\\n[tbl*y]u)'"
                ));
            }
            self.line(".sp \\n[tbl*a]u");
        }
        if thick.is_some() {
            self.aside("\\D't -1'");
        }
    }

    /// End and begin lines down.
    fn change(&mut self, open: &mut Vec<u8>, bars: &[u8]) {
        let ended: Vec<u8> = open
            .iter()
            .zip(bars)
            .map(|(old, new)| if old == new { 0 } else { *old })
            .collect();
        if ended.iter().any(|b| *b > 0) {
            // They end at the first line of two.
            self.down(&ended);
            self.line(".nr tbl*t \\n[tbl*y]\n.nr tbl*y \\n[tbl*Y]\n.T#\n.nr tbl*y \\n[tbl*t]");
        }
        for (column, (old, new)) in open.iter().zip(bars).enumerate() {
            if old != new && *new > 0 {
                self.line(&format!(".nr tbl*v{column} \\n[tbl*y]"));
            }
        }
        *open = bars.to_vec();
        self.down(open);
    }

    /// Keep a line across with the row after it.
    fn rule_room(&mut self) {
        self.line(".nr tbl*h \\n[tbl*a]+1v\n.if \\n[.t]<\\n[tbl*h] .tbl*p");
    }

    /// A line across the table, except where an entry goes on.
    fn rule(&mut self, double: bool, next: Option<&Row>, (left, right): (&str, &str)) {
        self.rule_room();
        let mut lines = vec![];
        let mut from = Some(left.to_owned());
        if let Some(next) = next {
            for (column, entry) in next.entries.iter().enumerate() {
                let Some(entry) = entry else { continue };
                if entry.content != Content::Above {
                    continue;
                }
                let near = self.bars(column, 1).remove(0);
                if let Some(from) = from.take().filter(|_| column > 0) {
                    if from != near {
                        lines.push((from, near));
                    }
                }
                let end = column + entry.span;
                from = (end < self.count).then(|| self.bars(end, 1).remove(0));
            }
        }
        if let Some(from) = from {
            lines.push((from, right.to_owned()));
        }
        for line in 0..=usize::from(double) {
            self.advance();
            if line == 0 {
                self.line(".nr tbl*Y \\n[tbl*y]");
            }
            for (from, to) in &lines {
                self.across(from, to);
            }
        }
    }

    fn row(
        &mut self,
        number: usize,
        row: &Row,
        next: Option<&Row>,
        (left, right): (&str, &str),
        pieces: &[Piece],
    ) {
        let goes_on = |column: usize| {
            let below = next.and_then(|n| n.entries[column].as_ref());
            below.is_some_and(|b| b.content == Content::Above)
        };
        self.remember();
        let lines = |e: &Entry| match e.content {
            Content::Rule(double) | Content::Short(double) => Some(double),
            _ => None,
        };
        // Lines alone need no more room than a line across the table.
        let thin: Option<Vec<bool>> = row.entries.iter().flatten().map(lines).collect();
        if let Some(thin) = thin {
            let double = thin.contains(&true);
            self.rule_room();
            let mut line = String::new();
            for (column, entry) in row.entries.iter().enumerate() {
                if let Some(entry) = entry {
                    line += &self.entry(column, entry, row, (left, right));
                }
            }
            self.advance();
            self.line(".nr tbl*Y \\n[tbl*y]");
            let mut middle = "";
            if double {
                self.advance();
                middle = "-1p";
            }
            self.aside(&format!(
                "\\v'\\n[tbl*y]u-\\n[.d]u-1v+\\n[tbl*l]u{middle}'{line}"
            ));
            return;
        }
        self.line(".nr tbl*h 1v");
        for (column, entry) in row.entries.iter().enumerate() {
            let block = entry
                .as_ref()
                .is_some_and(|e| matches!(e.content, Content::Block(..)));
            if block && !goes_on(column) {
                self.line(&format!(
                    ".nr tbl*h \\n[tbl*h]>?\\n[tbl*h{number},{column}]"
                ));
            }
        }
        self.line(&format!(
            ".if \\n[.t]<\\n[tbl*h] .tbl*p\n.mk tbl*r{number}\n.nr tbl*b \\n[.d]"
        ));
        // Entries of one line are set together.
        let mut line = String::new();
        let mut later = vec![];
        let mut plain = false;
        for (column, entry) in row.entries.iter().enumerate() {
            let Some(entry) = entry else { continue };
            // A row of entries that go on takes no room.
            if goes_on(column) {
                continue;
            }
            plain |= !matches!(entry.content, Content::Block(..) | Content::Above);
            match &entry.content {
                Content::Block(..) => later.push((column, entry, number)),
                Content::Above => {
                    if let Some(Piece::Row(above)) = pieces.get(entry.top) {
                        if let Some(Some(above)) = above.entries.get(column) {
                            later.push((column, above, entry.top));
                        }
                    }
                }
                _ => {
                    let piece = self.entry(column, entry, row, (left, right));
                    match entry.key.raised {
                        true => line += &format!("\\v'-.5v'{piece}\\v'.5v'"),
                        false => line += &piece,
                    }
                }
            }
        }
        if plain {
            self.line(&format!("\\&{line}"));
            self.line(".nr tbl*b \\n[.d]");
        }
        // The row reaches down to the end of what begins above it.
        for (column, entry, top) in &later {
            let height = match entry.content {
                Content::Block(..) => format!("\\n[tbl*h{top},{column}]"),
                _ => "1v".into(),
            };
            self.line(&format!(".nr tbl*b \\n[tbl*b]>?(\\n[tbl*r{top}]+{height})"));
        }
        for (column, entry, top) in &later {
            let (start, end) = (
                format!("\\n[tbl*c{column}]"),
                format!("\\n[tbl*e{}]", column + entry.span - 1),
            );
            let height = match entry.content {
                Content::Block(..) => format!("\\n[tbl*h{top},{column}]"),
                _ => "1v".into(),
            };
            let free = format!("(\\n[tbl*b]-\\n[tbl*r{top}]-{height})");
            let down = match () {
                () if *top == number || entry.key.top => "0".into(),
                () if entry.key.bottom => free,
                () => format!("({free}/2)"),
            };
            self.line(&format!(
                ".nr tbl*t \\n[tbl*r{top}]+{down}\n.sp |\\n[tbl*t]u"
            ));
            if let Content::Block(..) = entry.content {
                let wide = format!("\\n[tbl*x{top},{column}]");
                let x = match entry.key.kind {
                    'r' => format!("{end}-{wide}"),
                    'c' => format!("{start}+({end}-{start}-{wide}/2)"),
                    'a' => format!("{start}+\\n[tbl*n]"),
                    _ => start,
                };
                self.line(".nr tbl*i \\n[.i]\n.nr tbl*s \\n[.v]");
                if let Some(spacing) = &entry.key.spacing {
                    self.line(&format!(".vs {spacing}"));
                }
                self.line(&format!(
                    ".nr tbl*x{column} {x}\n.in +\\n[tbl*x{column}]u\n.tbl*d{top},{column}\n\
                     .in \\n[tbl*i]u\n.vs \\n[tbl*s]u"
                ));
            } else {
                let piece = self.entry(*column, entry, row, (left, right));
                self.line(&format!("\\&{piece}"));
            }
        }
        if !later.is_empty() {
            self.line(".sp |\\n[tbl*b]u");
        }
        self.line(".nr tbl*y \\n[tbl*b]+\\n[tbl*l]\n.nr tbl*Y \\n[tbl*y]");
    }

    /// The text or the lines of an entry, with a motion to their place.
    fn entry(
        &mut self,
        column: usize,
        entry: &Entry,
        row: &Row,
        (left, right): (&str, &str),
    ) -> String {
        let start = format!("\\n[tbl*c{column}]");
        let end = format!("\\n[tbl*e{}]", column + entry.span - 1);
        let line = |from: &str, to: &str, double: bool| {
            let one = |by: &str| {
                format!("\\h'|{from}'\\v'-\\n[tbl*l]u{by}'\\D'l ({to}-{from}) 0'\\v'\\n[tbl*l]u'")
            };
            match double {
                false => one(""),
                true => one("-1p") + "\\v'1p'" + &one("+1p") + "\\v'-1p'",
            }
        };
        match &entry.content {
            Content::Empty | Content::Above | Content::Block(..) => String::new(),
            Content::Rule(double) => {
                let bars = self.all_bars(row);
                let far = column + entry.span;
                let from = match column {
                    0 => left.to_owned(),
                    _ => self
                        .bars(column, bars[column].max(1))
                        .pop()
                        .unwrap_or_default(),
                };
                let to = match far == self.count {
                    true => right.to_owned(),
                    false => self.bars(far, bars[far].max(1)).remove(0),
                };
                line(&from, &to, *double)
            }
            Content::Short(double) => line(&format!("{start}u"), &format!("{end}u"), *double),
            Content::Repeat(what) => {
                let text = Self::dressed(&entry.key, what);
                let Some((q, _)) = around(&text) else {
                    return String::new();
                };
                // As many as fit.
                format!(
                    "\\h'|{start}u'{}\\l{q}({end}u-{start}u)\\&{what}{q}\\*[tbl*0]",
                    text.split(what.as_str()).next().unwrap_or_default()
                )
            }
            Content::Text(text) => {
                let whole = Self::dressed(&entry.key, text);
                let own = wide(&whole);
                let split = units(text, &self.options);
                let place = format!("{column},{}", entry.span);
                let center = format!("{start}+({end}-{start}-{own}/2)");
                let x = match (entry.key.kind, split) {
                    ('r', _) => format!("{end}-{own}"),
                    ('c', _) => center,
                    ('a', _) => format!("{start}+({end}-{start}-\\n[tbl*A{place}]/2)"),
                    ('n', Some(at)) => {
                        let before = wide(&Self::dressed(&entry.key, &text[..at]));
                        format!(
                            "{start}+({end}-{start}-\\n[tbl*W{place}]-\\n[tbl*P{place}]/2)\
                             +\\n[tbl*W{place}]-{before}"
                        )
                    }
                    ('n', None) => center,
                    _ => start,
                };
                self.line(&format!(".nr tbl*x{column} {x}"));
                format!("\\h'|\\n[tbl*x{column}]u'{whole}")
            }
        }
    }
}

/// Tables for a web page, which the browser lays out. The formatter only sets the text.
impl Tables {
    fn page(&mut self, parts: Vec<Part>, problems: &mut Vec<(usize, String)>) {
        let pieces = self.pieces(parts, problems);
        let frame = |double: bool| if double { "3px double" } else { "1px solid" };
        // Each row with the line above it, and the line below the last one.
        let mut rows: Vec<(usize, &Row, Option<bool>)> = Vec::new();
        let mut above = None;
        for (at, piece) in pieces.iter().enumerate() {
            match piece {
                Piece::Row(row) => rows.push((at, row, above.take())),
                Piece::Rule(double) => above = Some(above == Some(true) || *double),
                Piece::Request(_) => (),
            }
        }
        let mut whole = String::new();
        if self.options.expand {
            whole += "width:100%;";
        }
        match self.options.boxed {
            tables::Boxed::No => (),
            tables::Boxed::Single => whole += "border:1px solid;",
            tables::Boxed::Double => whole += "border:3px double;",
        }
        if let Some(double) = above {
            let _ = write!(whole, "border-bottom:{};", frame(double));
        }
        let place = if self.options.center {
            "center"
        } else {
            "left"
        };
        self.line(&format!(
            ".br\n.nr TW 1\n.output x X devtag:.table {place} {whole}"
        ));
        for (i, (at, row, above)) in rows.iter().enumerate() {
            self.line(".output x X devtag:.tr");
            for (column, entry) in row.entries.iter().enumerate() {
                let Some(entry) = entry.as_ref().filter(|e| e.content != Content::Above) else {
                    continue;
                };
                let last = column + entry.span;
                let covers = |(_, row, _): &&(usize, &Row, Option<bool>)| {
                    let below = row.entries.get(column).and_then(Option::as_ref);
                    below.is_some_and(|e| e.content == Content::Above && e.top == *at)
                };
                let high = 1 + rows[i + 1..].iter().take_while(covers).count();
                let mut style = String::from("padding:0 .5em;");
                style += match entry.key.kind {
                    'r' | 'n' => "text-align:right;",
                    'c' => "text-align:center;",
                    'a' => "padding-left:1.5em;",
                    _ => "",
                };
                if self.options.all {
                    style += "border:1px solid;";
                }
                if let Some(double) = above {
                    let _ = write!(style, "border-top:{};", frame(*double));
                }
                for (side, bars) in [
                    ("left", row.bars.get(column).filter(|_| column == 0)),
                    ("right", row.bars.get(last)),
                ] {
                    if let Some(bars) = bars.filter(|bars| **bars > 0) {
                        let _ = write!(style, "border-{side}:{};", frame(*bars > 1));
                    }
                }
                if entry.key.bottom {
                    style += "vertical-align:bottom;";
                }
                let mut tag = String::new();
                if entry.span > 1 {
                    let _ = write!(tag, " colspan=\"{}\"", entry.span);
                }
                if high > 1 {
                    let _ = write!(tag, " rowspan=\"{high}\"");
                }
                let style = style.trim_end_matches(';');
                self.line(&format!(
                    ".output x X devtag:.td <td{tag} style=\"{style}\">"
                ));
                self.cell(entry);
            }
        }
        self.line(".output x X devtag:./table");
    }

    fn cell(&mut self, entry: &Entry) {
        let (mut before, mut after) = (String::new(), String::new());
        if let Some(font) = &entry.key.font {
            let _ = write!(before, "\\f[{font}]");
            after += "\\f[]";
        }
        if let Some(size) = &entry.key.size {
            let _ = write!(before, "\\s[{size}]");
            after += "\\s0";
        }
        match &entry.content {
            Content::Text(text) | Content::Repeat(text) => {
                self.line(&format!("\\&{before}{text}{after}"));
            }
            Content::Block(line, text) => {
                if !before.is_empty() {
                    self.line(&format!("\\&{before}\\c"));
                }
                self.line(&format!(".lf {line}\n{}", text.trim_end_matches('\n')));
                if !after.is_empty() {
                    self.line(&format!("\\&{after}"));
                }
            }
            Content::Rule(_) | Content::Short(_) => {
                self.line(".output x X devtag:.rule");
            }
            Content::Empty | Content::Above => (),
        }
        self.line(".br");
    }
}

/// Every entry with its column.
fn entries(pieces: &[Piece]) -> impl Iterator<Item = (usize, &Entry)> {
    let rows = pieces.iter().filter_map(|piece| match piece {
        Piece::Row(row) => Some(row),
        _ => None,
    });
    rows.flat_map(|row| {
        row.entries
            .iter()
            .enumerate()
            .filter_map(|(c, e)| Some((c, e.as_ref()?)))
    })
}

/// The lines of a table without the option for equations: eqn, which reads them next, would
/// take the delimiters in it for an empty one.
fn undelimited(lines: &[String]) -> Vec<String> {
    let mut lines = lines.to_vec();
    let Some(last) = lines.iter().position(|line| line.contains(';')) else {
        return lines;
    };
    for line in &mut lines[..=last] {
        let Some(at) = line.to_ascii_lowercase().find("delim") else {
            continue;
        };
        let after = line[at + 5..].trim_start();
        let length = after
            .char_indices()
            .nth(3)
            .filter(|_| after.starts_with('('))
            .map(|(i, _)| i);
        if let Some((rest, true)) = length.map(|i| (&after[i + 1..], after[i..].starts_with(')'))) {
            *line = format!("{}{rest}", &line[..at]);
        }
    }
    lines
}

/// Set the tables of one document.
fn document(
    name: &str,
    text: &str,
    (old, web): (bool, bool),
    reach: &Reach,
    err: &mut dyn Write,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut lines = text.split_terminator('\n');
    let mut shown = if name == "-" {
        "<standard input>"
    } else {
        name
    };
    let mut number = 0;
    let mut defined = false;
    let begins = |line: &str, name: &str| {
        line.strip_prefix(name)
            .is_some_and(|rest| old || rest.is_empty() || rest.starts_with(' '))
    };
    // Without a space, -C would have named another macro.
    let spaced = |line: &str| match line.as_bytes().get(3) {
        Some(c) if *c != b' ' => format!("{} {}\n", &line[..3], &line[3..]),
        _ => format!("{line}\n"),
    };
    while let Some(line) = lines.next() {
        number += 1;
        if let Some((next, name)) = line.strip_prefix(".lf ").and_then(source::place) {
            number = next.wrapping_sub(1);
            shown = name.unwrap_or(shown);
        }
        if !begins(line, ".TS") {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if !std::mem::replace(&mut defined, true) {
            // Documents may use tables without a macro package.
            for name in ["TS", "T&", "TE"] {
                let _ = writeln!(out, ".if !d {name} \\{{\\\n.de {name}\n..\n.\\}}");
            }
        }
        out.push_str(&spaced(line));
        let begun = number;
        let mut inside: Vec<String> = Vec::new();
        let mut joined = false;
        let mut ended = None;
        for line in lines.by_ref() {
            number += 1;
            if begins(line, ".TE") {
                ended = Some(line);
                break;
            }
            let goes_on = line.ends_with('\\') && !line.ends_with("\\\\");
            let part = if goes_on {
                &line[..line.len() - 1]
            } else {
                line
            };
            match inside.last_mut().filter(|_| joined) {
                Some(last) => last.push_str(part),
                None => inside.push(part.to_owned()),
            }
            joined = goes_on;
        }
        let mut say = |line: usize, what: &str| {
            let _ = writeln!(err, "tbl:{shown}:{line}: error: {what}");
        };
        if ended.is_none() {
            say(number, "end of input before '.TE'");
        }
        let raw = format!("{}\n.TE\n", undelimited(&inside).join("\n"));
        let formatted = tables::read(inside, number).and_then(|table| {
            let Table {
                options,
                formats,
                parts,
                line,
            } = table;
            let count = formats
                .iter()
                .map(|f| f.keys.len())
                .max()
                .unwrap_or(1)
                .max(1);
            if count > MOST as usize {
                return Err("too many columns".into());
            }
            let mut tables = Tables {
                out: String::new(),
                count,
                options,
                formats,
                reach: reach.clone(),
                spent: false,
            };
            let mut problems = vec![];
            if web {
                tables.page(parts, &mut problems);
            } else {
                tables.table(parts, line, shown, &mut problems);
            }
            match tables.spent {
                true => Err("the page holds too much text".into()),
                false => Ok((tables.out, problems)),
            }
        });
        match formatted {
            Ok((roff, problems)) => {
                for (line, problem) in problems {
                    say(line, &problem);
                }
                if web {
                    out += &roff;
                    if let Some(line) = ended {
                        out.push_str(&spaced(line));
                    }
                    let _ = writeln!(out, ".lf {}", number + 1);
                    continue;
                }
                // The formatter of this project sets the tables of terminals itself.
                let _ = write!(
                    out,
                    ".if !\\n[tbl*set] .ig tbl*1\n.lf {begun}\n.tbl*set\n{raw}.tbl*1\n\
                     .if \\n[tbl*set] .ig tbl*2\n{roff}.tbl*2\n"
                );
            }
            Err(why) => say(number, &format!("{why}; giving up on this table")),
        }
        if let Some(line) = ended {
            let _ = write!(out, ".lf {number}\n{}", spaced(line));
        }
    }
    out
}

/// Set the tables of documents, as groff's -t does.
pub fn filter(context: &Context, documents: &mut Vec<Document>, err: &mut dyn Write) -> bool {
    let web = context.device == bu_roff::Device::Html;
    run((context.old, web), &context.reach, documents, err);
    // A table that cannot be set is left out, and is no failure.
    true
}

fn run(how: (bool, bool), reach: &Reach, documents: &mut [Document], err: &mut dyn Write) {
    for file in documents {
        if !file
            .text
            .split(|b| *b == b'\n')
            .any(|line| line.starts_with(b".TS"))
        {
            continue;
        }
        let text = document(&file.name, &source::characters(&file.text), how, reach, err);
        file.text = source::bytes(&text);
    }
}

const SYNOPSIS: &str = "\
usage: tbl [-C] [FILE...]
usage: tbl {-v | --version}
usage: tbl --help
";
const HELP: &str = "
Turn the tables between .TS and .TE in each FILE, or standard input, into roff.

  -C                  know .TS and .TE whatever character follows them
  -v, --version       show the version and exit
      --help          show this help and exit
";

pub fn main(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    const OPTIONS: &[Spec] = &[
        Spec::short_only("C", 'C'),
        Spec::short_value("T", 'T'),
        Spec::new("version", Some('v'), Flag),
        Spec::new("help", None, Flag),
    ];
    crate::filters::command(
        "tbl",
        SYNOPSIS,
        HELP,
        OPTIONS,
        argv,
        version,
        |parsed, documents| {
            let old = parsed.options.iter().any(|o| o.name == "C");
            run((old, false), &Reach::Any, documents, &mut std::io::stderr());
            Ok(0)
        },
    )
}
