//! The language of tbl(1): the options, formats, and data of a table, as the
//! formatter and the tbl command read them.
use std::{rc::Rc, vec::IntoIter};

/// The most columns or lines that one number in a table can ask for. No page
/// needs as many, and each takes memory.
pub const MOST: i64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boxed {
    No,
    Single,
    Double,
}

#[derive(Debug)]
pub struct Options {
    pub tab: char,
    pub point: char,
    pub center: bool,
    pub expand: bool,
    pub boxed: Boxed,
    pub all: bool,
    pub no_spaces: bool,
    /// The characters around equations.
    pub delimiters: Option<(char, char)>,
    /// How thick lines are, in points.
    pub thickness: Option<String>,
    /// Do not say that a table is too wide.
    pub no_warnings: bool,
}

/// One column of a row's format.
#[derive(Clone, Debug, Default)]
pub struct Key {
    /// `l`, `r`, `c`, `n`, `a`, `s`, `^`, `_`, or `=`.
    pub kind: char,
    pub font: Option<String>,
    pub least: Option<String>,
    pub separation: Option<i64>,
    pub expand: bool,
    pub equal: bool,
    pub ignored: bool,
    pub top: bool,
    pub bottom: bool,
    /// Half a line higher.
    pub raised: bool,
    /// The size of its letters, and the distance of its lines: points, or a change with a sign.
    pub size: Option<String>,
    pub spacing: Option<String>,
    /// A macro to call before a text block.
    pub before: Option<String>,
}

/// A row's format, with how many vertical lines are before each column and
/// after the last.
#[derive(Clone, Debug, Default)]
pub struct Format {
    pub keys: Vec<Rc<Key>>,
    pub bars: Vec<u8>,
}

/// What stands in one place of a row.
#[derive(Clone, Debug)]
pub enum Cell {
    Source(String),
    /// A text block's first line in the file, and its source.
    Text(usize, String),
}

#[derive(Clone, Debug)]
pub enum Part {
    /// A row's format, its data, and their line in the file.
    Row(Rc<Format>, Vec<Cell>, usize),
    /// A line across the table, or two.
    Rule(bool),
    Request(String),
}

#[derive(Debug)]
pub struct Table {
    pub options: Options,
    /// The formats of every part of it.
    pub formats: Vec<Rc<Format>>,
    pub parts: Vec<Part>,
    /// The line of the file where its data start.
    pub line: usize,
}

/// Read the lines between `.TS` and `.TE`. The last one is before line `end`.
pub fn read(lines: Vec<String>, end: usize) -> Result<Table, String> {
    let mut lines = lines.into_iter();
    let lines = &mut lines;
    let first = lines.as_slice().first().cloned().unwrap_or_default();
    let choices = if first.trim_end().ends_with(';') {
        lines.next();
        options(&first)?
    } else if let Some((before, after)) = first.split_once(';') {
        // Options and a format may share a line.
        lines.next();
        let mut rest = vec![after.to_owned()];
        rest.extend(lines.by_ref());
        *lines = rest.into_iter();
        options(before)?
    } else {
        options("")?
    };
    let mut formats_now = formats(lines)?;
    // The lines of a macro are not counted, and an included file can end within
    // the table, so there can be more of them than this.
    let data = end.saturating_sub(lines.len());
    let mut all_formats = formats_now.clone();
    let mut parts = vec![];
    let mut row = 0;
    // Every row has a place for every column.
    let widest = |formats: &[Rc<Format>]| formats.iter().map(|f| f.keys.len()).max();
    let mut columns = widest(&all_formats).unwrap_or(1);
    while let Some(line) = lines.next() {
        if parts.len().saturating_mul(columns) > 1_000_000 {
            return Err("too many entries".into());
        }
        if line.starts_with(".T&") {
            formats_now = formats(lines)?;
            all_formats.extend(formats_now.iter().cloned());
            columns = columns.max(widest(&formats_now).unwrap_or(1));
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
        let most = widest(&formats_now);
        while let Some(format) = formats_now.get(row) {
            let whole = Some(format.keys.len()) == most;
            if !whole || !format.keys.iter().all(|key| is_rule(key.kind)) {
                break;
            }
            parts.push(Part::Row(
                format.clone(),
                vec![],
                end.saturating_sub(lines.len()),
            ));
            row += 1;
        }
        if matches!(line.as_str(), "_" | "=") {
            parts.push(Part::Rule(line == "="));
            continue;
        }
        let format = formats_now[row.min(formats_now.len() - 1)].clone();
        row += 1;
        let at = end.saturating_sub(lines.len() + 1);
        let cells = table_cells(line, choices.tab, lines, end);
        parts.push(Part::Row(format, cells, at));
    }
    if !parts
        .iter()
        .any(|p| matches!(p, Part::Row(..) | Part::Rule(_)))
    {
        return Err("no real data".into());
    }
    Ok(Table {
        options: choices,
        formats: all_formats,
        parts,
        line: data,
    })
}

pub fn is_rule(kind: char) -> bool {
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
        delimiters: None,
        thickness: None,
        no_warnings: false,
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
            "delim" => {
                let mut chars = value.chars();
                options.delimiters = Some((|| Some((chars.next()?, chars.next()?)))())
                    .filter(Option::is_some)
                    .ok_or("option 'delim' requires two characters")?;
            }
            "linesize" => options.thickness = Some(value.trim().to_owned()),
            "nowarn" => options.no_warnings = true,
            "nokeep" | "experimental" => (),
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

/// A modifier's name: `(name)`, or one or two characters.
fn name(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    while matches!(chars.peek(), Some(' ' | '\t')) {
        chars.next();
    }
    let mut name = String::new();
    if chars.next_if_eq(&'(').is_some() {
        name.extend(chars.by_ref().take_while(|c| *c != ')'));
    } else {
        name.extend(chars.next());
        name.extend(chars.next_if(char::is_ascii_alphanumeric));
    }
    name
}

/// Read formats from the start of `lines`. The last one ends in a period.
fn formats(lines: &mut IntoIter<String>) -> Result<Vec<Rc<Format>>, String> {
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
                    rows.push(Rc::new(std::mem::take(&mut row)));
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
                        key.font = Some(name(&mut chars));
                    }
                    'w' => {
                        chars.next();
                        key.least = Some(argument(&mut chars));
                        key.expand = false;
                    }
                    'p' => {
                        chars.next();
                        key.size = Some(argument(&mut chars));
                    }
                    'v' => {
                        chars.next();
                        key.spacing = Some(argument(&mut chars));
                    }
                    'm' => {
                        chars.next();
                        key.before = Some(name(&mut chars));
                    }
                    'x' => {
                        chars.next();
                        key.expand = true;
                        (key.equal, key.least) = (false, None);
                    }
                    'e' => {
                        chars.next();
                        (key.equal, key.expand) = (true, false);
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
                        key.raised = true;
                    }
                    // What follows a bar is still about this column.
                    '|' => {
                        chars.next();
                        bars += 1;
                    }
                    _ => break,
                }
            }
            row.keys.push(key.into());
        }
        if !row.keys.is_empty() || bars > 0 {
            row.bars.push(bars.min(2));
            rows.push(row.into());
        }
        if finished {
            return if rows.iter().all(|row| row.keys.is_empty()) {
                Err("no format".into())
            } else if rows
                .last()
                .is_some_and(|row| row.keys.iter().all(|k| is_rule(k.kind)))
            {
                Err("last row of format is all lines".into())
            } else {
                Ok(rows)
            };
        }
    }
    Err("end of input while processing table format".into())
}

/// Split a line of data into cells, reading on for text blocks. A cell's
/// text is apart when it is a block. The table ends in line `end`.
fn table_cells(line: String, tab: char, lines: &mut IntoIter<String>, end: usize) -> Vec<Cell> {
    let mut cells = vec![];
    let mut line = line;
    loop {
        let mut parts: Vec<&str> = line.split(tab).collect();
        let opens = parts.last().is_some_and(|last| last.trim_end() == "T{");
        if opens {
            parts.pop();
        }
        cells.extend(parts.iter().map(|part| Cell::Source((*part).to_owned())));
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
        cells.push(Cell::Text(first, block));
        match after.as_deref().and_then(|rest| rest.strip_prefix(tab)) {
            Some(rest) => line = rest.to_owned(),
            None => return cells,
        }
    }
}
