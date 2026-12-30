//! Tables, as tbl(1) describes them. The original turns a table into troff
//! requests; here the formatter sets it directly.
use super::{
    input::{text, Item, Kind},
    layout::{quantum, width, Glyph, Partial, Style},
    page::Diversion,
    tty::{joined, DOWN, LEFT, RIGHT, UP},
    Fault, Node, Troff, HORIZONTAL, VERTICAL,
};
use std::collections::HashMap;

/// The most columns or lines that one number in a table can ask for. No page
/// needs as many, and each takes memory.
const MOST: i64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boxed {
    No,
    Single,
    Double,
}

#[derive(Debug)]
struct Options {
    tab: char,
    point: char,
    center: bool,
    expand: bool,
    boxed: Boxed,
    all: bool,
    no_spaces: bool,
}

/// One column of a row's format.
#[derive(Clone, Debug, Default)]
struct Key {
    /// `l`, `r`, `c`, `n`, `a`, `s`, `^`, `_`, or `=`.
    kind: char,
    font: Option<String>,
    least: Option<String>,
    separation: Option<i64>,
    expand: bool,
    equal: bool,
    ignored: bool,
    top: bool,
    bottom: bool,
}

/// A row's format, with how many vertical lines are before each column and
/// after the last.
#[derive(Clone, Debug, Default)]
struct Format {
    keys: Vec<Key>,
    bars: Vec<u8>,
}

#[derive(Clone, Debug)]
enum Content {
    Empty,
    Line(Vec<Node>),
    /// What the input has for it.
    Source(String),
    /// A text block's first line in the file and its source, until the width of
    /// its column is known.
    Text(usize, String),
    Block(Vec<Vec<Node>>),
    /// `_` or `=`, as wide as the column.
    Rule,
    /// `\_` or `\=`, as wide as the column's text.
    Short,
    /// `\Rx`.
    Repeat(Vec<Node>),
    /// `\^`: the entry above goes on.
    Above,
}

#[derive(Clone, Debug)]
struct Entry {
    content: Content,
    /// How many columns it covers.
    span: usize,
    /// How many the entry above covers that this one goes on with.
    covers: usize,
    key: Key,
    width: i64,
}

#[derive(Debug)]
struct Row {
    entries: Vec<Option<Entry>>,
    bars: Vec<u8>,
    /// Whether it has nothing but lines across.
    ruled: bool,
}

#[derive(Debug)]
enum Part {
    /// A row that is read and not yet set.
    Data(Format, Vec<Content>),
    Row(Row),
    Rule,
    Request(String),
}

fn rows(parts: &mut [Part]) -> impl Iterator<Item = &mut Row> {
    parts.iter_mut().filter_map(|part| match part {
        Part::Row(row) => Some(row),
        _ => None,
    })
}

fn is_rule(kind: char) -> bool {
    matches!(kind, '_' | '=')
}

/// Whether a line of data is a request rather than text.
fn is_request(line: &str) -> bool {
    let mut chars = line.chars();
    chars.next() == Some('.') && !chars.next().is_some_and(|c| c.is_ascii_digit())
        || line.starts_with('\'')
}

fn options(line: &str) -> Result<Options, String> {
    let mut options = Options {
        tab: '\t',
        point: '.',
        center: false,
        expand: false,
        boxed: Boxed::No,
        all: false,
        no_spaces: false,
    };
    let mut rest = line.trim_end().trim_end_matches(';');
    loop {
        rest = rest.trim_start_matches([' ', '\t', ',']);
        if rest.is_empty() {
            return Ok(options);
        }
        let end = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        rest = after;
        let mut value = "";
        if let Some(inside) = rest.trim_start().strip_prefix('(') {
            // The argument may itself be a parenthesis.
            let end = inside
                .char_indices()
                .skip(1)
                .find(|(_, c)| *c == ')')
                .map_or(inside.len(), |(i, _)| i);
            value = &inside[..end];
            rest = inside.get(end + 1..).unwrap_or("");
        }
        let first = value.chars().next();
        match word.to_ascii_lowercase().as_str() {
            "tab" => options.tab = first.ok_or("option 'tab' requires an argument")?,
            "decimalpoint" => {
                options.point = first.ok_or("option 'decimalpoint' requires an argument")?;
            }
            "center" | "centre" => options.center = true,
            "expand" => options.expand = true,
            "box" | "frame" => options.boxed = Boxed::Single,
            "doublebox" | "doubleframe" => options.boxed = Boxed::Double,
            "allbox" => {
                options.boxed = Boxed::Single;
                options.all = true;
            }
            "nospaces" => options.no_spaces = true,
            // These change nothing on a terminal without equations.
            "delim" | "linesize" | "nokeep" | "nowarn" | "experimental" => (),
            "" => return Err(format!("unexpected character in options '{line}'")),
            _ => return Err(format!("unrecognized global option '{word}'")),
        }
    }
}

/// A modifier's number: `(expression)` or a signed number.
fn argument(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    while matches!(chars.peek(), Some(' ' | '\t')) {
        chars.next();
    }
    let mut value = String::new();
    if chars.next_if_eq(&'(').is_some() {
        for c in chars.by_ref().take_while(|c| *c != ')') {
            value.push(c);
        }
        return value;
    }
    if let Some(sign) = chars.next_if(|c| matches!(c, '+' | '-')) {
        value.push(sign);
    }
    while let Some(c) = chars.next_if(char::is_ascii_digit) {
        value.push(c);
    }
    value
}

/// Read formats from the start of `lines`. The last one ends in a period.
fn formats(lines: &mut std::vec::IntoIter<String>) -> Result<Vec<Format>, String> {
    let mut rows = vec![];
    for line in lines.by_ref() {
        let mut row = Format::default();
        let mut bars = 0;
        let mut finished = false;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            let kind = c.to_ascii_lowercase();
            match kind {
                ' ' | '\t' => continue,
                '|' => {
                    bars += 1;
                    continue;
                }
                ',' => {
                    row.bars.push(std::mem::take(&mut bars));
                    rows.push(std::mem::take(&mut row));
                    continue;
                }
                '.' => {
                    finished = true;
                    break;
                }
                'l' | 'r' | 'c' | 'n' | 'a' | 's' | '^' | '_' | '-' | '=' => (),
                _ => return Err(format!("unrecognized column classifier '{c}'")),
            }
            row.bars.push(std::mem::take(&mut bars).min(2));
            let mut key = Key {
                kind: if kind == '-' { '_' } else { kind },
                ..Key::default()
            };
            while let Some(&c) = chars.peek() {
                match c.to_ascii_lowercase() {
                    ' ' | '\t' => {
                        chars.next();
                    }
                    '0'..='9' => {
                        let columns = argument(&mut chars).parse::<i64>();
                        key.separation = columns.ok().map(|n| n.min(MOST));
                    }
                    'b' | 'i' => {
                        chars.next();
                        key.font = Some(c.to_ascii_uppercase().to_string());
                    }
                    'f' => {
                        chars.next();
                        while matches!(chars.peek(), Some(' ' | '\t')) {
                            chars.next();
                        }
                        let mut name = String::new();
                        if chars.next_if_eq(&'(').is_some() {
                            name.extend(chars.by_ref().take_while(|c| *c != ')'));
                        } else {
                            name.extend(chars.next());
                            name.extend(chars.next_if(|c| c.is_ascii_alphanumeric()));
                        }
                        key.font = Some(name);
                    }
                    'w' => {
                        chars.next();
                        key.least = Some(argument(&mut chars));
                        key.expand = false;
                    }
                    'p' | 'v' | 'm' => {
                        chars.next();
                        argument(&mut chars);
                    }
                    'x' => {
                        chars.next();
                        key.expand = true;
                    }
                    'e' => {
                        chars.next();
                        key.equal = true;
                    }
                    'z' => {
                        chars.next();
                        key.ignored = true;
                    }
                    't' => {
                        chars.next();
                        key.top = true;
                    }
                    'd' => {
                        chars.next();
                        key.bottom = true;
                    }
                    'u' => {
                        chars.next();
                    }
                    // What follows a bar is still about this column.
                    '|' => {
                        chars.next();
                        bars += 1;
                    }
                    _ => break,
                }
            }
            row.keys.push(key);
        }
        if !row.keys.is_empty() || bars > 0 {
            row.bars.push(bars.min(2));
            rows.push(row);
        }
        if finished {
            return if rows.iter().all(|row| row.keys.is_empty()) {
                Err("no format".into())
            } else {
                Ok(rows)
            };
        }
    }
    Err("end of input while processing table format".into())
}

/// Where a number's units end: at `\&`, or before the last point that a digit
/// follows, or after the last digit.
fn units(nodes: &[Node], point: char) -> Option<usize> {
    let code = |i: usize| match nodes.get(i) {
        Some(Node::Glyph(g)) => Some(g.code),
        _ => None,
    };
    let digit = |i: usize| code(i).is_some_and(|c| c.is_ascii_digit());
    if let Some(at) = nodes.iter().position(|n| *n == Node::Dummy) {
        return Some(at);
    }
    let points = (0..nodes.len()).rev();
    for i in points {
        if code(i) == Some(point) && digit(i + 1) {
            return Some(i);
        }
    }
    (0..nodes.len()).rev().find(|&i| digit(i)).map(|i| i + 1)
}

/// The columns of a table: where each starts and how wide it is.
#[derive(Clone, Debug, Default)]
struct Columns {
    width: Vec<i64>,
    /// The space after each column but the last.
    gap: Vec<i64>,
    /// The widths of what is before and after the units of numbers.
    whole: Vec<i64>,
    part: Vec<i64>,
    /// The widest entry that an `a` puts in the middle of its column.
    alpha: Vec<i64>,
    /// The space for a line at the left and at the right.
    before: i64,
    after: i64,
}

impl Columns {
    fn start(&self, column: usize) -> i64 {
        self.before
            + self.width[..column].iter().sum::<i64>()
            + self.gap[..column].iter().sum::<i64>()
    }

    fn end(&self, column: usize) -> i64 {
        self.start(column) + self.width[column]
    }

    fn total(&self) -> i64 {
        self.end(self.width.len() - 1) + self.after
    }

    fn covered(&self, column: usize, span: usize) -> i64 {
        self.end(column + span - 1) - self.start(column)
    }

    /// Where the lines before `column` are, or after the last one.
    fn bars(&self, column: usize, count: u8) -> Vec<i64> {
        if count == 0 {
            return vec![];
        }
        let n = self.width.len();
        let place = if column == 0 {
            0
        } else if column == n {
            self.total() - HORIZONTAL
        } else {
            let middle = self.end(column - 1) + self.gap[column - 1] / 2;
            if count == 2 {
                let left = middle - HORIZONTAL / 2;
                return vec![left, left + HORIZONTAL];
            }
            middle
        };
        vec![place]
    }
}

impl Troff<'_> {
    /// Set the table whose `.TS` was just read.
    pub(crate) fn table(&mut self) {
        let mut lines = self.table_lines().into_iter();
        if let Err(why) = self.set_table(&mut lines) {
            self.say_as("tbl", &format!("error: {why}; giving up on this table"));
        }
    }

    /// The table's lines as they are in the input, up to `.TE`.
    fn table_lines(&mut self) -> Vec<String> {
        let mut lines = vec![];
        let mut line = String::new();
        loop {
            let item = self.raw();
            match item {
                Some(Item::Char('\n')) | None => {
                    if line.starts_with(".TE") {
                        return lines;
                    }
                    if item.is_none() && line.is_empty() {
                        self.say_as("tbl", "error: end of input before '.TE'");
                        return lines;
                    }
                    if line.ends_with('\\') && !line.ends_with("\\\\") {
                        line.pop();
                    } else {
                        lines.push(std::mem::take(&mut line));
                    }
                }
                Some(Item::Char(c)) => line.push(c),
                _ => (),
            }
        }
    }

    fn set_table(&mut self, lines: &mut std::vec::IntoIter<String>) -> Result<(), String> {
        let mut first = lines.as_slice().first().cloned().unwrap_or_default();
        let choices = if first.trim_end().ends_with(';') {
            lines.next();
            options(&first)?
        } else {
            // Options and a format may share a line.
            let mut choices = options("")?;
            if let Some((before, after)) = first.split_once(';') {
                choices = options(before)?;
                first = after.to_owned();
                lines.next();
                let mut rest = vec![first];
                rest.extend(lines.by_ref());
                *lines = rest.into_iter();
            }
            choices
        };
        let end = self.line;
        let mut formats_now = formats(lines)?;
        // The lines of a macro are not counted, and an included file can end within
        // the table, so there can be more of them than this.
        let data = end.saturating_sub(lines.len());
        let mut all_formats = formats_now.clone();
        let mut parts = vec![];
        let mut row = 0;
        while let Some(line) = lines.next() {
            if line.starts_with(".T&") {
                formats_now = formats(lines)?;
                all_formats.extend(formats_now.iter().cloned());
                row = 0;
                continue;
            }
            if is_request(&line) {
                if !line.starts_with(".\\\"") {
                    parts.push(Part::Request(line));
                }
                continue;
            }
            // A format of lines alone takes no data.
            let most = formats_now.iter().map(|f| f.keys.len()).max();
            while let Some(format) = formats_now.get(row) {
                let whole = Some(format.keys.len()) == most;
                if !whole || !format.keys.iter().all(|key| is_rule(key.kind)) {
                    break;
                }
                parts.push(Part::Data(format.clone(), vec![]));
                row += 1;
            }
            if matches!(line.as_str(), "_" | "=") {
                parts.push(Part::Rule);
                continue;
            }
            let format = formats_now[row.min(formats_now.len() - 1)].clone();
            row += 1;
            let cells = table_cells(line, choices.tab, lines, end);
            parts.push(Part::Data(format, cells));
        }
        if !parts
            .iter()
            .any(|p| matches!(p, Part::Data(..) | Part::Rule))
        {
            return Err("no real data".into());
        }
        self.break_line(false);
        let count = all_formats.iter().map(|f| f.keys.len()).max().unwrap_or(1);
        let mut above = vec![];
        let mut set = Vec::with_capacity(parts.len());
        for part in parts {
            set.push(match part {
                Part::Data(format, cells) => {
                    let row = self.table_row(&format, count, cells, &above, &choices);
                    above = row
                        .entries
                        .iter()
                        .map(|e| e.as_ref().map(|e| e.covers))
                        .collect();
                    Part::Row(row)
                }
                other => other,
            });
        }
        let mut parts = set;
        let columns = self.columns(&all_formats, &mut parts, count, &choices, data);
        self.draw(&columns, &parts, &choices);
        Ok(())
    }

    /// Match a row's data with its format.
    fn table_row(
        &mut self,
        format: &Format,
        count: usize,
        cells: Vec<Content>,
        above: &[Option<usize>],
        choices: &Options,
    ) -> Row {
        let mut entries: Vec<Option<Entry>> = vec![];
        let mut cells = cells.into_iter();
        let mut last = None;
        // Data past the format's columns are at the left of columns.
        let mut keys = format.keys.clone();
        keys.resize_with(count.max(keys.len()), || Key {
            kind: 'l',
            ..Key::default()
        });
        for (i, key) in keys.iter().enumerate() {
            if key.kind == 's' && last.is_some() {
                let at: usize = last.unwrap_or(0);
                if let Some(Some(entry)) = entries.get_mut(at) {
                    entry.span += 1;
                    if !matches!(entry.content, Content::Above) {
                        entry.covers = entry.span;
                    }
                }
                entries.push(None);
                continue;
            }
            let mut content = cells.next().unwrap_or(Content::Empty);
            match key.kind {
                '^' => content = Content::Above,
                '_' | '=' => content = Content::Rule,
                _ => (),
            }
            let content = match content {
                Content::Line(_) => unreachable!("cells are sources"),
                Content::Source(source) => self.table_entry(&source, key, choices),
                other => other,
            };
            let content = match content {
                Content::Above if !matches!(above.get(i), Some(Some(_))) => {
                    if !above.is_empty() {
                        self.say_as("tbl", "error: impossible vertical span");
                    }
                    Content::Empty
                }
                other => other,
            };
            last = Some(i);
            entries.push(Some(Entry {
                width: match &content {
                    Content::Line(nodes) => width(nodes),
                    _ => 0,
                },
                span: 1,
                covers: match (&content, above.get(i)) {
                    (Content::Above, Some(Some(covers))) => *covers,
                    _ => 1,
                },
                content,
                key: key.clone(),
            }));
        }
        let mut bars = format.bars.clone();
        bars.resize(count + 1, 0);
        entries.resize_with(count, || None);
        let mut own = entries[..format.keys.len()].iter().flatten();
        let ruled = own.all(|e| matches!(e.content, Content::Rule));
        Row {
            entries,
            bars,
            ruled,
        }
    }

    fn table_entry(&mut self, source: &str, key: &Key, choices: &Options) -> Content {
        let source = if choices.no_spaces {
            source.trim_matches(' ')
        } else {
            source
        };
        match source {
            "" => return Content::Empty,
            "_" | "=" => return Content::Rule,
            "\\_" | "\\=" => return Content::Short,
            "\\^" => return Content::Above,
            _ => (),
        }
        if let Some(repeated) = source.strip_prefix("\\R") {
            return Content::Repeat(self.nodes_of(&text(repeated)));
        }
        Content::Line(self.in_font(key, |troff| troff.nodes_of(&text(source))))
    }

    fn in_font<T>(&mut self, key: &Key, then: impl FnOnce(&mut Self) -> T) -> T {
        let fonts = (self.env.font, self.env.previous_font);
        if let Some(font) = &key.font {
            self.select_font(font);
        }
        let made = then(self);
        (self.env.font, self.env.previous_font) = fonts;
        made
    }

    /// Fill a text block to a width. `place` is its row and column.
    fn text_block(
        &mut self,
        (line, source): (usize, &str),
        key: &Key,
        length: i64,
        place: (usize, usize),
    ) -> Vec<Vec<Node>> {
        let mut env = self.env.clone();
        env.partial = Partial::default();
        env.length = length;
        env.indent = 0;
        env.temporary = None;
        env.margin = None;
        env.input_trap = None;
        env.fill = true;
        let outside = std::mem::replace(&mut self.env, env);
        self.diversions.push(Diversion {
            // What messages call it, by its row and column.
            name: format!("3tbd{},{}", place.0, place.1),
            items: vec![],
            position: 0,
            width: 0,
            trap: None,
            outside: None,
            mark: 0,
            no_space: std::mem::take(&mut self.top.no_space),
        });
        let depth = self.diversions.len();
        let fonts = (self.env.font, self.env.previous_font);
        if let Some(font) = &key.font {
            self.select_font(font);
        }
        self.run_text(source, Some(line));
        self.break_line(false);
        (self.env.font, self.env.previous_font) = fonts;
        while self.diversions.len() > depth {
            self.end_diversion();
        }
        let mut items = vec![];
        if let Some(d) = self.diversions.pop() {
            self.top.no_space = d.no_space;
            items = d.items;
        }
        let from_left = self.env.from_left;
        self.env = outside;
        self.env.from_left = from_left;
        let mut lines: Vec<Vec<Node>> = vec![];
        let mut line = vec![];
        for item in items {
            match item {
                Item::Node(node) => line.push((*node).clone()),
                Item::Char('\n') => lines.push(std::mem::take(&mut line)),
                Item::Vertical(n) => {
                    for _ in 0..quantum(n.min(MOST * VERTICAL), VERTICAL) / VERTICAL {
                        lines.push(vec![]);
                    }
                }
                _ => (),
            }
        }
        lines
    }

    /// Process text now, in the middle of whatever caused it.
    fn run_text(&mut self, source: &str, line: Option<usize>) {
        let hold = std::mem::take(&mut self.hold);
        let floor = std::mem::replace(&mut self.floor, self.frames.len());
        let tok = self.tok.clone();
        let before = self.line;
        match line {
            // Messages about it say where it is in the file.
            Some(line) => {
                let name = self.file_name();
                self.push(text(source).into(), Kind::File, &name, None);
                self.renumber(line, String::new());
            }
            None => self.push(text(source).into(), Kind::Text, "", None),
        }
        self.run();
        self.line = before;
        self.tok = tok;
        self.hold = hold;
        self.floor = floor;
    }

    /// Settle how wide the columns are, and fill the text blocks to that. The
    /// table's data start at `line`.
    fn columns(
        &mut self,
        formats: &[Format],
        parts: &mut [Part],
        count: usize,
        choices: &Options,
        line: usize,
    ) -> Columns {
        let keys = |column: usize| formats.iter().filter_map(move |f| f.keys.get(column));
        let mut columns = Columns {
            width: vec![0; count],
            whole: vec![0; count],
            part: vec![0; count],
            alpha: vec![0; count],
            ..Columns::default()
        };
        for column in 0..count {
            let least = keys(column).filter_map(|k| k.least.as_ref());
            let least: Vec<String> = least.cloned().collect();
            for expression in least {
                let n = self.measure(&expression, 'n').unwrap_or(0);
                let n = n.min(MOST * HORIZONTAL);
                columns.width[column] = columns.width[column].max(n);
            }
            if column + 1 < count {
                let gap = keys(column).filter_map(|k| k.separation).max().unwrap_or(3);
                columns.gap.push(gap * HORIZONTAL);
            }
        }
        let edge = |at_end: bool| {
            choices.boxed != Boxed::No
                || formats.iter().any(|f| {
                    let bar = if at_end {
                        f.keys.len() == count && f.bars.last().is_some_and(|b| *b > 0)
                    } else {
                        f.bars.first().is_some_and(|b| *b > 0)
                    };
                    bar
                })
        };
        columns.before = if edge(false) { 2 * HORIZONTAL } else { 0 };
        columns.after = if edge(true) { 2 * HORIZONTAL } else { 0 };
        let given = columns.width.clone();
        let expands: Vec<bool> = (0..count).map(|c| keys(c).any(|k| k.expand)).collect();
        let length = self.env.length;

        // Text blocks in columns that do not expand are filled to what the
        // other entries need, and no less than their share of the line.
        widen(&mut columns, parts, choices);
        let mut needed = columns.clone();
        for (at, row) in rows(parts).enumerate() {
            for (column, entry) in row.entries.iter_mut().enumerate() {
                let Some(entry) = entry else {
                    continue;
                };
                if expands[column..column + entry.span].contains(&true) {
                    continue;
                }
                if let Content::Text(line, source) = &entry.content {
                    let mut fill = needed.covered(column, entry.span);
                    if entry.span > 1 || given[column] == 0 {
                        let share = length * entry.span as i64 / (count as i64 + 1);
                        fill = fill.max(quantum(share, HORIZONTAL));
                    }
                    let lines = self.text_block((*line, source), &entry.key, fill, (at, column));
                    entry.width = lines.iter().map(|l| width(l)).max().unwrap_or(0);
                    entry.content = Content::Block(lines);
                    // Filling a block leaves `.ll` without the length before.
                    self.env.previous_length = length;
                    if entry.span == 1 {
                        needed.width[column] = needed.width[column].max(entry.width);
                    }
                }
            }
        }
        widen(&mut columns, parts, choices);
        for width in columns.width.iter_mut().filter(|width| **width == 0) {
            *width = HORIZONTAL;
        }
        for column in 0..count {
            if keys(column).any(|k| k.equal) {
                let most = (0..count).filter(|c| keys(*c).any(|k| k.equal));
                let most = most.map(|c| columns.width[c]).max().unwrap_or(0);
                columns.width[column] = most;
            }
        }
        let space = self.env.length - self.env.indent;
        if columns.total() > space {
            let problem = "warning: table wider than line length minus indentation";
            let _ = writeln!(self.err, "{}:{line}: {problem}", self.file_name());
        }
        let expanding = expands.iter().filter(|x| **x).count() as i64;
        if expanding > 0 {
            let more = (space - columns.total()).max(0) / expanding;
            for (width, _) in columns.width.iter_mut().zip(&expands).filter(|(_, x)| **x) {
                *width += more;
            }
            for (at, row) in rows(parts).enumerate() {
                for (column, entry) in row.entries.iter_mut().enumerate() {
                    let Some(entry) = entry else {
                        continue;
                    };
                    if let Content::Text(line, source) = &entry.content {
                        let fill = columns.covered(column, entry.span);
                        let lines =
                            self.text_block((*line, source), &entry.key, fill, (at, column));
                        entry.width = lines.iter().map(|l| width(l)).max().unwrap_or(0);
                        entry.content = Content::Block(lines);
                        // A word wider than its column widens it.
                        if entry.span == 1 {
                            let width = &mut columns.width[column];
                            *width = (*width).max(entry.width);
                        }
                    }
                }
            }
        } else if choices.expand {
            let edges = (columns.before + columns.after) / 2;
            let gaps: i64 = columns.gap.iter().sum::<i64>() + edges;
            let text: i64 = columns.width.iter().sum();
            if gaps > 0 && space > text {
                let unit = (space - text) / (gaps / HORIZONTAL);
                for gap in &mut columns.gap {
                    *gap = (*gap / HORIZONTAL * unit).max(*gap);
                }
            }
        }
        columns
    }

    fn draw(&mut self, columns: &Columns, parts: &[Part], choices: &Options) {
        let count = columns.width.len();
        let mut parts: Vec<&Part> = parts.iter().collect();
        if choices.all {
            // Every row has a line under it.
            let mut ruled = vec![];
            for (i, part) in parts.iter().enumerate() {
                let next = parts[i + 1..]
                    .iter()
                    .find(|p| !matches!(p, Part::Request(_)));
                ruled.push(*part);
                if matches!(part, Part::Row(_)) && next.is_some() {
                    ruled.push(&Part::Rule);
                }
            }
            parts = ruled;
        }
        let bars_of = |row: &Row| -> Vec<u8> {
            let mut bars = row.bars.clone();
            if choices.all {
                for bar in &mut bars[1..count] {
                    *bar = (*bar).max(1);
                }
            }
            for (column, entry) in row.entries.iter().enumerate() {
                if let Some(entry) = entry {
                    // Text covers the lines between its columns.
                    if !matches!(entry.content, Content::Rule) {
                        bars[column + 1..column + entry.covers].fill(0);
                    }
                }
            }
            if choices.boxed != Boxed::No {
                bars[0] = 1;
                bars[count] = 1;
            }
            bars
        };
        // Lay the rows out, one element for each line of output.
        let mut lines: Vec<Line> = vec![];
        let mut open: Vec<Option<(usize, &Entry)>> = vec![None; count];
        let boxed = choices.boxed != Boxed::No;
        if choices.boxed == Boxed::Double {
            lines.push(Line::frame(DOWN));
        }
        if boxed {
            lines.push(Line::rule());
        }
        let first_row = parts.iter().position(|p| !matches!(p, Part::Request(_)));
        // The lines down the table, each from the middle of a line of output
        // to the middle of another.
        let mut runs: Vec<Run> = vec![];
        let starts_open = match first_row.map(|i| parts[i]) {
            Some(Part::Row(row)) if !boxed => row.bars.iter().any(|b| *b > 0),
            _ => false,
        };
        if starts_open {
            lines.push(Line::default());
        }
        let mut after = lines.len().saturating_sub(1);
        for (i, part) in parts.iter().enumerate() {
            let next = parts[i + 1..].iter().find_map(|p| match p {
                Part::Row(row) => Some(row),
                _ => None,
            });
            match part {
                Part::Data(..) => (),
                Part::Request(request) => {
                    let blank = request
                        .strip_prefix(".sp")
                        .filter(|rest| rest.is_empty() || rest.starts_with(' '))
                        .map(|rest| match rest.trim() {
                            "" => VERTICAL,
                            rest => self.measure(rest, 'v').unwrap_or(VERTICAL),
                        });
                    if let Some(distance) = blank {
                        for _ in 0..quantum(distance.min(MOST * VERTICAL), VERTICAL) / VERTICAL {
                            lines.push(Line::default());
                        }
                    } else {
                        lines.push(Line {
                            request: Some(request.clone()),
                            ..Line::default()
                        });
                    }
                }
                Part::Rule => {
                    let mut line = Line::rule();
                    if let Some(next) = next {
                        // An entry that goes on has no line through it.
                        for (column, entry) in next.entries.iter().enumerate() {
                            let on = entry.as_ref();
                            let on = on.is_some_and(|e| matches!(e.content, Content::Above));
                            if let Some((_, entry)) = open[column].filter(|_| on) {
                                line.gaps.push((column, entry.span));
                            }
                        }
                    }
                    if let Some(run) = runs.last_mut().filter(|run| !run.ended) {
                        run.to = lines.len();
                        // Lines go on to the last of several rules.
                        let more = &parts[i + 1..];
                        let more = more.iter().find(|p| !matches!(p, Part::Request(_)));
                        run.ended = !matches!(more, Some(Part::Rule));
                    }
                    after = lines.len();
                    lines.push(line);
                }
                Part::Row(row) => {
                    // Whether an entry continues in the next row.
                    let goes_on = |column: usize| {
                        let below = next.and_then(|n| n.entries[column].as_ref());
                        below.is_some_and(|b| matches!(b.content, Content::Above))
                    };
                    let bars = bars_of(row);
                    let from = lines.len();
                    let mut run_bars = bars.clone();
                    if let Some(run) = runs.last_mut() {
                        run.ended = true;
                    }
                    if row.ruled {
                        // A line down only reaches a line across from a row
                        // that has it too.
                        let before = runs.last().map(|run| &run.bars);
                        for (column, bar) in run_bars.iter_mut().enumerate() {
                            *bar = before.map_or(0, |bars| bars[column].min(*bar));
                        }
                    }
                    let height = row
                        .entries
                        .iter()
                        .enumerate()
                        .filter_map(|(column, entry)| Some((column, entry.as_ref()?)))
                        .map(|(column, entry)| match &entry.content {
                            Content::Block(lines) if !goes_on(column) => lines.len(),
                            Content::Above => 0,
                            _ => 1,
                        })
                        .max()
                        .unwrap_or(0);
                    let mut end = from + height;
                    for (column, entry) in row.entries.iter().enumerate() {
                        // The last of an entry's rows has room for its rest.
                        let on = entry.as_ref();
                        let ends = on.is_some_and(|e| matches!(e.content, Content::Above))
                            && !goes_on(column);
                        if let Some((top, entry)) = open[column].filter(|_| ends) {
                            if let Content::Block(block) = &entry.content {
                                end = end.max(top + block.len());
                            }
                        }
                    }
                    lines.resize_with(end, || Line {
                        bars: bars.clone(),
                        ..Line::default()
                    });
                    for (column, entry) in row.entries.iter().enumerate() {
                        let Some(entry) = entry else {
                            continue;
                        };
                        if !matches!(entry.content, Content::Above) {
                            open[column] = Some((from, entry));
                        }
                        if goes_on(column) {
                            continue;
                        }
                        if let Some((mut top, entry)) = open[column].take() {
                            if top != from {
                                // In the middle of the rows that it has.
                                let height = match &entry.content {
                                    Content::Block(lines) => lines.len(),
                                    _ => 1,
                                };
                                let free = lines[top..].len().saturating_sub(height);
                                top += match &entry.key {
                                    key if key.top => 0,
                                    key if key.bottom => free,
                                    _ => free / 2,
                                };
                            }
                            let beside = row.entries.get(column + entry.span);
                            let beside = beside.and_then(|entry| entry.as_ref());
                            // Lines that the format asks for share no corner.
                            let meets = is_rule(entry.key.kind)
                                && beside.is_some_and(|b| is_rule(b.key.kind));
                            let point = choices.point;
                            place(columns, &mut lines[top..], column, entry, meets, point);
                        }
                    }
                    runs.push(Run {
                        from: after,
                        to: lines.len().saturating_sub(1),
                        ended: false,
                        bars: run_bars,
                    });
                    after = lines.len().saturating_sub(1);
                }
            }
        }
        if boxed {
            lines.push(Line::rule());
            let mut edges = vec![0; count + 1];
            edges[0] = 1;
            edges[count] = 1;
            runs.push(Run {
                from: usize::from(choices.boxed == Boxed::Double),
                to: 0,
                ended: false,
                bars: edges,
            });
        }
        // Text blocks that set nothing can leave a table without a line.
        let last = lines.len().saturating_sub(1);
        for run in runs.iter_mut().filter(|run| !run.ended) {
            run.to = last;
        }
        if choices.boxed == Boxed::Double {
            lines.push(Line::frame(UP));
        }
        self.print_table(columns, lines, &runs, starts_open, choices);
    }

    fn print_table(
        &mut self,
        columns: &Columns,
        lines: Vec<Line>,
        runs: &[Run],
        starts_open: bool,
        choices: &Options,
    ) {
        let mut margin = self.env.indent;
        let space = self.env.length - self.env.indent;
        if choices.center {
            // A line at the left edge counts for one more.
            let edge = if columns.before > 0 { HORIZONTAL } else { 0 };
            margin += quantum((space - columns.total() - edge) / 2, HORIZONTAL);
            margin = margin.max(0);
        }
        self.env.temporary = None;
        // The columns of the device, from the start of its line.
        let at = |x: i64| margin + quantum(x, HORIZONTAL);
        // The arms of the lines in each place.
        let mut grid: Vec<HashMap<i64, u8>> = vec![HashMap::new(); lines.len()];
        let places = |bars: &[u8]| -> Vec<i64> {
            bars.iter()
                .enumerate()
                .flat_map(|(column, &n)| columns.bars(column, n))
                .map(at)
                .collect()
        };
        for (i, line) in lines.iter().enumerate() {
            for &(from, to) in &line.strokes {
                stroke(&mut grid[i], at(from), at(to));
            }
        }
        let right = if columns.after > 0 {
            columns.total() - HORIZONTAL
        } else {
            columns.total()
        };
        for run in runs {
            for x in places(&run.bars) {
                for (i, line) in grid.iter_mut().enumerate().take(run.to + 1).skip(run.from) {
                    let up = if i > run.from { UP } else { 0 };
                    let down = if i < run.to { DOWN } else { 0 };
                    *line.entry(x).or_default() |= up | down;
                }
            }
        }
        for (i, line) in lines.iter().enumerate().filter(|(_, line)| line.rule) {
            let mut from = at(0);
            let right = at(right);
            for &(column, span) in &line.gaps {
                let near = at(columns.bars(column, 1)[0]);
                if near > from {
                    stroke(&mut grid[i], from, near);
                }
                from = at(columns.bars(column + span, 1)[0]);
            }
            if line.ends != 0 {
                *grid[i].entry(at(0)).or_default() |= line.ends;
                *grid[i].entry(right).or_default() |= line.ends;
            }
            if from < right || line.gaps.is_empty() {
                stroke(&mut grid[i], from, right);
            }
        }
        if starts_open && self.top.no_space && self.diversions.is_empty() {
            self.space(-VERTICAL);
        }
        for (line, arms) in lines.into_iter().zip(grid) {
            if self.fault == Some(Fault::Failed) {
                return;
            }
            if let Some(request) = line.request {
                self.run_text(&format!("{request}\n"), None);
                self.break_line(false);
                continue;
            }
            let texts = line.texts.into_iter();
            let texts = texts.map(|(x, nodes)| (at(x), nodes)).collect();
            let nodes = self.table_line(&arms, texts);
            self.output(nodes);
        }
    }

    /// One line of output: the lines, then the text over them.
    fn table_line(&mut self, arms: &HashMap<i64, u8>, texts: Vec<(i64, Vec<Node>)>) -> Vec<Node> {
        let lines = arms.iter().map(|(&x, &a)| (x, vec![self.line_piece(a)]));
        let mut pieces: Vec<(i64, Vec<Node>)> = lines.collect();
        pieces.sort_by_key(|(x, _)| *x);
        pieces.extend(texts);
        let mut out = vec![];
        let mut at = 0;
        for (x, nodes) in pieces {
            if x != at {
                out.push(Node::Motion(x - at));
            }
            at = x + width(&nodes);
            out.extend(nodes);
        }
        out
    }

    fn line_piece(&self, arms: u8) -> Node {
        let c = joined(arms, self.settings.device);
        Node::Glyph(Glyph {
            text: c.to_string().into(),
            id: super::faces::NAMELESS,
            width: HORIZONTAL,
            style: Style::default(),
            code: ' ',
            linked: false,
            track: 0,
        })
    }
}

/// A stretch of rows with the same lines before their columns.
#[derive(Debug)]
struct Run {
    from: usize,
    to: usize,
    ended: bool,
    bars: Vec<u8>,
}

/// A line of the output.
#[derive(Debug, Default)]
struct Line {
    rule: bool,
    bars: Vec<u8>,
    /// The arms at the ends of a rule that no other line meets.
    ends: u8,
    /// Columns that a rule leaves out.
    gaps: Vec<(usize, usize)>,
    /// Lines across single columns.
    strokes: Vec<(i64, i64)>,
    texts: Vec<(i64, Vec<Node>)>,
    request: Option<String>,
}

impl Line {
    /// How many lines there are before a column, or where one would be.
    fn count(&self, column: usize) -> u8 {
        self.bars.get(column).map_or(1, |count| (*count).max(1))
    }

    fn rule() -> Self {
        Self {
            rule: true,
            ..Self::default()
        }
    }

    /// The outer line of a double box, which stands on its own.
    fn frame(ends: u8) -> Self {
        Self {
            ends,
            ..Self::rule()
        }
    }
}

fn stroke(row: &mut HashMap<i64, u8>, from: i64, to: i64) {
    let mut x = from;
    while x <= to {
        let mut arms = 0;
        if x > from {
            arms |= LEFT;
        }
        if x < to {
            arms |= RIGHT;
        }
        *row.entry(x).or_default() |= arms;
        x += HORIZONTAL;
    }
}

/// Give the columns the widths that their entries need.
fn widen(columns: &mut Columns, parts: &[Part], choices: &Options) {
    let rows = || {
        parts.iter().filter_map(|p| match p {
            Part::Row(row) => Some(row),
            _ => None,
        })
    };
    for row in rows() {
        for (column, entry) in row.entries.iter().enumerate() {
            let Some(entry) = entry.as_ref().filter(|e| e.span == 1 && !e.key.ignored) else {
                continue;
            };
            let mut wide = entry.width;
            if entry.key.kind == 'n' {
                if let Content::Line(nodes) = &entry.content {
                    if let Some(at) = units(nodes, choices.point) {
                        let (whole, part) = (width(&nodes[..at]), width(&nodes[at..]));
                        columns.whole[column] = columns.whole[column].max(whole);
                        columns.part[column] = columns.part[column].max(part);
                        wide = columns.whole[column] + columns.part[column];
                    }
                }
            }
            if entry.key.kind == 'a' {
                columns.alpha[column] = columns.alpha[column].max(entry.width);
            }
            columns.width[column] = columns.width[column].max(wide);
        }
    }
    for width in columns.width.iter_mut().filter(|width| **width == 0) {
        *width = HORIZONTAL;
    }
    for row in rows() {
        for (column, entry) in row.entries.iter().enumerate() {
            let Some(entry) = entry.as_ref().filter(|e| e.span > 1 && !e.key.ignored) else {
                continue;
            };
            let more = entry.width - columns.covered(column, entry.span);
            if more > 0 {
                for width in &mut columns.width[column..column + entry.span] {
                    *width += more / entry.span as i64;
                }
            }
        }
    }
}

/// Put an entry's text into the lines that it has.
/// `meets` tells that a line across the next column goes on from this one.
/// `point` is the character before a number's decimals.
fn place(
    columns: &Columns,
    lines: &mut [Line],
    column: usize,
    entry: &Entry,
    meets: bool,
    point: char,
) {
    let from = columns.start(column);
    let wide = columns.covered(column, entry.span);
    let align = |nodes: &[Node]| -> i64 {
        let own = width(nodes);
        match entry.key.kind {
            'r' => from + wide - own,
            'c' => from + (wide - own) / 2,
            'a' => from + (wide - columns.alpha[column].max(own)) / 2,
            'n' => match units(nodes, point) {
                Some(at) if entry.span == 1 => {
                    let number = columns.whole[column] + columns.part[column];
                    let lead = (wide - number) / 2 + columns.whole[column] - width(&nodes[..at]);
                    from + lead
                }
                _ => from + (wide - own) / 2,
            },
            _ => from,
        }
    };
    match &entry.content {
        Content::Line(nodes) => {
            lines[0].texts.push((align(nodes), nodes.clone()));
        }
        Content::Block(block) => {
            // A block is set whole, so its lines keep their places.
            let widest = block.iter().map(|l| width(l)).max().unwrap_or(0);
            let x = match entry.key.kind {
                'r' => from + wide - widest,
                'c' => from + (wide - widest) / 2,
                _ => from,
            };
            for (line, nodes) in lines.iter_mut().zip(block) {
                line.texts.push((x, nodes.clone()));
            }
        }
        Content::Rule => {
            let count = columns.width.len();
            // Of a double line, the nearer one ends the rule.
            let end = column + entry.span;
            let near = columns.bars(column, lines[0].count(column));
            let near = *near.last().unwrap_or(&0);
            let bars = columns.bars(end, lines[0].count(end));
            let far = match bars[..] {
                [_, last] if meets => last,
                // The next line has the corner to itself.
                [only] if meets => only - HORIZONTAL,
                _ => bars[0],
            };
            let left = if column == 0 { 0 } else { near };
            let right = if column + entry.span == count && columns.after == 0 {
                columns.total()
            } else {
                far
            };
            lines[0].strokes.push((left, right));
        }
        Content::Short => {
            lines[0].strokes.push((from, from + wide));
        }
        Content::Repeat(nodes) => {
            let own = width(nodes);
            if own > 0 {
                let repeated = std::iter::repeat_n(nodes, (wide / own) as usize);
                let nodes = repeated.flatten().cloned().collect();
                lines[0].texts.push((from, nodes));
            }
        }
        _ => (),
    }
}

/// Split a line of data into cells, reading on for text blocks. A cell's
/// text is apart when it is a block. The table ends in line `end`.
fn table_cells(
    line: String,
    tab: char,
    lines: &mut std::vec::IntoIter<String>,
    end: usize,
) -> Vec<Content> {
    let mut cells = vec![];
    let mut line = line;
    loop {
        let mut parts: Vec<&str> = line.split(tab).collect();
        let opens = parts.last().is_some_and(|last| last.trim_end() == "T{");
        if opens {
            parts.pop();
        }
        cells.extend(parts.iter().map(|part| Content::Source((*part).to_owned())));
        if !opens {
            return cells;
        }
        let first = end.saturating_sub(lines.len());
        let mut block = String::new();
        let mut after = None;
        for text in lines.by_ref() {
            if let Some(rest) = text.strip_prefix("T}") {
                after = Some(rest.to_owned());
                break;
            }
            block.push_str(&text);
            block.push('\n');
        }
        if block.is_empty() {
            block.push('\n');
        }
        cells.push(Content::Text(first, block));
        match after.as_deref().and_then(|rest| rest.strip_prefix(tab)) {
            Some(rest) => line = rest.to_owned(),
            None => return cells,
        }
    }
}
