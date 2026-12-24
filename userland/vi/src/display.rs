//! Horizontal scrolling keeps a long line and its cursor together.
//! Number field and ruler placement follow the vi and view captures.
use crate::edit::Visual;
use crate::motion::{next, Pos, Shape};
use bu_bytes::{ByteSlice, Unit};
use bu_lines::{coded, Columns, ListChars};
use bu_screen::Key;
use std::io::Write;

pub(crate) const PLAIN: Columns = Columns {
    tabstop: 8,
    list: false,
};

/// The most steps of a search that only shows where a pattern matches, for a tenth of a
/// second or so.
const SHOWN: usize = 4_000_000;

/// How a character stands out.
#[derive(Clone, Copy, PartialEq)]
enum Mark {
    None,
    Selected,
    /// It matches the last search.
    Match,
}

impl Mark {
    // ECMA-48 SGR: negative image, or black on yellow.
    fn on(self) -> &'static [u8] {
        match self {
            Mark::None => b"",
            Mark::Selected => b"\x1b[7m",
            Mark::Match => b"\x1b[30;43m",
        }
    }
    fn off(self) -> &'static [u8] {
        match self {
            Mark::None => b"",
            Mark::Selected => b"\x1b[27m",
            Mark::Match => b"\x1b[39;49m",
        }
    }
}

/// What list shows in a line, and where the blanks around its text end and start.
struct Shown<'a> {
    chars: &'a ListChars,
    lead: usize,
    trail: usize,
}

impl Shown<'_> {
    /// What stands for a blank at an offset. A tab has several cells.
    fn blank(&self, at: usize, unit: Unit) -> Option<char> {
        let chars = self.chars;
        match unit {
            Unit::Scalar(' ') if at >= self.trail && chars.trail.is_some() => chars.trail,
            Unit::Scalar(' ') if at < self.lead && chars.lead.is_some() => chars.lead,
            Unit::Scalar(' ') => chars.space,
            Unit::Scalar('\u{a0}' | '\u{202f}') => chars.nbsp,
            _ => None,
        }
    }
}

fn render(
    columns: Columns,
    list: Option<&ListChars>,
    out: &mut Vec<u8>,
    line: &[u8],
    left: usize,
    cols: usize,
    mark: impl Fn(usize, usize, usize) -> Mark,
) {
    let mut col: usize = 0;
    let mut shown = Mark::None;
    let right = left.saturating_add(cols);
    let list = list.map(|chars| {
        let blank = |b: &u8| matches!(b, b' ' | b'\t');
        let trail = line.iter().rev().take_while(|b| blank(b)).count();
        Shown {
            chars,
            lead: line.iter().take_while(|b| blank(b)).count(),
            trail: line.len() - trail,
        }
    });
    let mut utf8 = [0; 4];
    for (i, u) in line.unit_indices() {
        let n = columns.cells(u, col);
        let end = col.saturating_add(n);
        if end > right {
            if matches!(u, Unit::Scalar('\t')) && !columns.list {
                out.resize(out.len() + right.saturating_sub(col.max(left)), b' ');
            }
            col = end;
            break;
        }
        if col < left {
            col = end;
            if col > left {
                out.resize(out.len() + col - left, b' ')
            }
            continue;
        }
        let wanted = mark(i, col, n);
        if shown != wanted {
            out.extend_from_slice(shown.off());
            out.extend_from_slice(wanted.on());
            shown = wanted;
        }
        if let Some(code) = coded(u) {
            out.extend(code.bytes());
            col = end;
            continue;
        }
        let stands = list.as_ref().and_then(|list| list.blank(i, u));
        match u {
            _ if stands.is_some() => {
                let c = stands.unwrap_or(' ');
                out.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
            }
            Unit::Scalar('\t') if !columns.list => {
                let chars = list.as_ref().and_then(|list| list.chars.tab);
                let (first, second, last) = chars.unwrap_or((' ', ' ', None));
                for cell in 0..n {
                    let c = match last {
                        Some(last) if cell + 1 == n => last,
                        _ if cell == 0 => first,
                        _ => second,
                    };
                    out.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
                }
            }
            // ASCII caret notation.
            Unit::Scalar(c) if c.is_ascii_control() => out.extend([b'^', c as u8 ^ 0x40]),
            _ => out.extend_from_slice(&line[i..i + u.width()]),
        }
        col = end;
    }
    out.extend_from_slice(shown.off());
    if let Some(c) = list.and_then(|list| list.chars.eol) {
        if (left..right).contains(&col) {
            out.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
        }
    }
}

impl Visual {
    /// The mode, as showmode shows it, and the register that a macro goes to.
    pub(crate) fn mode(&self) -> String {
        let paste = if self.editor.flag("paste") {
            " (paste)"
        } else {
            ""
        };
        let mut mode = if !self.editor.flag("showmode") {
            String::new()
        } else if self.inserting {
            let kind = if self.insertion.replacing() {
                "REPLACE"
            } else {
                "INSERT"
            };
            format!("-- {kind}{paste} --")
        } else if self.insertion.once.is_some() {
            "-- (insert) --".into()
        } else {
            match self.anchor {
                Some((_, Shape::Lines)) => "-- VISUAL LINE --".into(),
                Some((_, Shape::Block)) => "-- VISUAL BLOCK --".into(),
                Some(_) => "-- VISUAL --".into(),
                None => String::new(),
            }
        };
        if let Some((name, _)) = self.recording {
            mode += &format!("recording @{}", char::from(name));
        }
        mode
    }

    /// The keys of a command that is not complete, or the size of what is selected.
    fn pending(&self) -> String {
        if !self.editor.flag("showcmd") {
            return String::new();
        }
        let Some((anchor, shape)) = self.anchor.filter(|_| self.is_between_keys()) else {
            let mut bytes = Vec::new();
            let quote = self.insertion.waiting().map(Key::Byte);
            let keys = match self.inserting {
                true => quote.as_slice(),
                false => &self.keys[..],
            };
            for key in keys.iter().chain(&self.waiting) {
                crate::typing::encode(key, &mut bytes);
            }
            let text: String = String::from_utf8_lossy(&bytes)
                .chars()
                .flat_map(|c| match c as u32 {
                    0..32 => vec!['^', char::from(c as u8 | 0x40)],
                    _ => vec![c],
                })
                .collect();
            // The last of them show.
            let skip = text.chars().count().saturating_sub(10);
            return text.chars().skip(skip).collect();
        };
        let (from, to) = (anchor.min(self.pos), anchor.max(self.pos));
        let rows = to.row - from.row + 1;
        match (shape, self.block()) {
            (Shape::Block, Some(block)) => {
                let width = match block.right {
                    usize::MAX => (self.columns().width(self.line(self.pos.row)) + 1)
                        .saturating_sub(block.left),
                    right => right + 1 - block.left,
                };
                format!("{rows}x{width}")
            }
            (Shape::Lines, _) => rows.to_string(),
            _ if rows > 1 => rows.to_string(),
            _ => {
                let line = self.line(from.row);
                let end = next(line, to.col).min(line.len());
                // The end of the line counts when the selection goes up to it.
                let past = usize::from(self.goal == Some(usize::MAX) || to.col >= line.len());
                let count = line[from.col..end].units().count() + past;
                let bytes = end - from.col + past;
                match count == bytes {
                    true => count.max(1).to_string(),
                    false => format!("{count}-{bytes}"),
                }
            }
        }
    }

    /// Where the lines on the screen match the last search, with hlsearch.
    fn found_on_screen(&self, height: usize, here: Pos) -> Vec<Vec<(usize, usize)>> {
        if let Some(((row, from), (_, to), _)) = self.editor.question() {
            let mut found = vec![Vec::new(); height];
            if let Some(found) = row.checked_sub(self.top).and_then(|at| found.get_mut(at)) {
                found.push((from, to));
            }
            return found;
        }
        let typing = self.typed_search();
        let all = self.editor.flag("hlsearch");
        if typing.is_none() && (self.unlit || !all) {
            return Vec::new();
        }
        let Some(re) = self.editor.search_again(typing.unwrap_or_default()) else {
            return Vec::new();
        };
        re.limit(SHOWN);
        let buffer = &self.editor.buffer;
        let mut found = vec![Vec::new(); height];
        // A match that starts in the line above can begin on the screen with \zs.
        for row in self.top.saturating_sub(1).max(1)..self.top + height {
            let mut at = 0;
            while let Ok(Some(hit)) = re.find_from(buffer, row, at) {
                let (from, to) = (hit.from(), hit.to());
                let line = buffer.line(from.row).unwrap_or_default();
                let end = if to.row > from.row {
                    line.len()
                } else {
                    to.col
                };
                let shown = from.row.checked_sub(self.top);
                if let Some(places) = shown.and_then(|at| found.get_mut(at)) {
                    if all || Pos::new(from.row, from.col) == here {
                        places.push((from.col, end));
                    }
                }
                at = end.max(next(line, from.col));
                if from.row > row || at >= line.len() {
                    break;
                }
            }
        }
        found
    }

    /// The pattern of a search that is being typed, with incsearch.
    fn typed_search(&self) -> Option<&[u8]> {
        let line = self.prompt.line();
        (matches!(self.asking, Some(b'/' | b'?'))
            && self.editor.flag("incsearch")
            && !line.is_empty())
        .then_some(line)
    }

    /// Where the search that is being typed goes, which the screen shows.
    fn preview(&self) -> Option<Pos> {
        let re = self.editor.search_again(self.typed_search()?)?;
        re.limit(SHOWN);
        self.search_with(&re, self.pos, self.asking == Some(b'?'), false, 1)
            .ok()
    }

    pub(crate) fn columns(&self) -> Columns {
        let tabstop = self.editor.num("tabstop");
        Columns {
            tabstop: if tabstop == 0 { PLAIN.tabstop } else { tabstop },
            // A tab that has characters of its own is as wide as without list.
            list: self.editor.flag("list") && self.list_chars().tab.is_none(),
        }
    }

    fn list_chars(&self) -> ListChars {
        ListChars::parse(self.editor.value("listchars")).unwrap_or_default()
    }
    pub fn frame(
        &mut self,
        rows: usize,
        cols: usize,
        window: Option<usize>,
    ) -> (Vec<Vec<u8>>, usize, usize) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        self.cols = cols;
        let columns = self.columns();
        let configured = self.editor.num("window");
        let window = if self.editor.open_mode() {
            1
        } else if configured == 0 {
            window.unwrap_or(rows)
        } else {
            configured
        };
        let height = rows.saturating_sub(1).min(window).max(1);
        self.height = height;
        // While a search is typed, the screen shows where it goes.
        let here = self.preview().unwrap_or(self.pos);
        self.follow(here);
        let relative = self.editor.flag("relativenumber");
        let numbered = self.editor.numbered();
        let found = self.found_on_screen(height, here);
        let typing = self.typed_search().is_some();
        let number = if numbered || relative {
            let least = self.editor.num("numberwidth");
            (self.end().to_string().len() + 1).max(least).min(cols - 1)
        } else {
            0
        };
        let line = self.line(here.row);
        let x = columns.width(&line[..here.col]);
        let available = cols - number;
        let cursor_width = line[here.col..]
            .units()
            .next()
            .map_or(1, |u| columns.cells(u, x).max(1));
        // The cursor is at the end of a tab, and at the start of any other character.
        let tab = line[here.col..].starts_with(b"\t") && !columns.list;
        let last = x.saturating_add(if tab { cursor_width - 1 } else { 0 });
        let cursor_x = if self.inserting { x } else { last };
        let left = x
            .saturating_add(cursor_width - 1)
            .saturating_sub(available - 1)
            .min(cursor_x);
        let mut cursor = (here.row - self.top + 1, number + (cursor_x - left) + 1);
        let block = self.block();
        let chars = self.list_chars();
        let list = Some(&chars).filter(|_| self.editor.flag("list"));
        let mut lines = vec![Vec::new(); rows];
        for (i, out) in lines.iter_mut().take(height).enumerate() {
            let row = self.top + i;
            if row > self.end() {
                out.push(b'~');
                continue;
            }
            if number > 0 {
                let w = number - 1;
                let num = match row.abs_diff(self.pos.row) {
                    0 if relative && numbered => format!("{row:<w$} "),
                    distance if relative => format!("{distance:>w$} "),
                    _ => format!("{row:>w$} "),
                };
                out.extend_from_slice(&num.as_bytes()[num.len() - number..]);
            }
            let text = self.line(row);
            let selected = |i: usize, col: usize, cells: usize| {
                self.anchor.is_some_and(|(a, shape)| {
                    let (start, end) = (a.min(self.pos), a.max(self.pos));
                    match shape {
                        Shape::Lines => (start.row..=end.row).contains(&row),
                        Shape::Block => block.is_some_and(|block| {
                            (block.top..=block.bottom).contains(&row)
                                && col + cells > block.left
                                && col <= block.right
                        }),
                        _ => (start..=end).contains(&Pos::new(row, i)),
                    }
                })
            };
            if text.is_empty() && selected(0, 0, 1) && list.is_none_or(|l| l.eol.is_none()) {
                out.extend_from_slice(b"\x1b[7m \x1b[27m")
            }
            let matched = found.get(i).map_or(&[][..], Vec::as_slice);
            render(
                columns,
                list,
                out,
                text,
                left,
                available,
                |i, col, cells| {
                    if selected(i, col, cells) {
                        Mark::Selected
                    } else if matched.iter().any(|&(from, to)| (from..to).contains(&i)) {
                        // Where a search that is typed goes stands out from the others.
                        match typing && row == here.row && i >= here.col {
                            true => Mark::Selected,
                            false => Mark::Match,
                        }
                    } else {
                        Mark::None
                    }
                },
            );
        }
        if let Some(pager) = &self.pager {
            let mut screen = pager.screen(&lines[..rows - 1], rows);
            for line in &mut screen {
                let text = std::mem::take(line);
                render(PLAIN, None, line, &text, 0, cols, |_, _, _| Mark::None);
            }
            let prompt = match pager.is_at_end() {
                true => crate::CONTINUE,
                false => "-- More --",
            };
            screen.push(prompt.into());
            return (screen, rows, prompt.len().min(cols - 1) + 1);
        }
        let pending = self.pending();
        let status = &mut lines[rows - 1];
        if let Some(c) = self.asking {
            status.clear();
            let column = PLAIN.width(self.prompt.before_cursor()) + 1;
            let shift = (column + 1).saturating_sub(cols);
            let mut text = vec![c];
            text.extend_from_slice(self.prompt.line());
            render(PLAIN, None, status, &text, shift, cols, |_, _, _| {
                Mark::None
            });
            cursor = (rows, column - shift + 1);
        } else if let Some((.., replacement)) = self.editor.question() {
            let text = [b"replace with ", replacement, b" (y/n/a/q/l/^E/^Y)?"].concat();
            status.clear();
            render(PLAIN, None, status, &text, 0, cols, |_, _, _| Mark::None);
            cursor = (rows, PLAIN.width(&text).min(cols - 1) + 1);
        } else if rows > 1 {
            let mode = self.mode();
            let msg = if self.message.is_empty() {
                mode.as_bytes()
            } else {
                &self.message
            };
            render(PLAIN, None, status, msg, 0, cols, |_, _, _| Mark::None);
            // view/suite readonly: reserve 18 columns for position and progress.
            let used = PLAIN.width(status);
            let ruler = self.editor.flag("ruler");
            if !ruler && !pending.is_empty() && used + 11 < cols {
                status.resize(status.len() + cols - 11 - used, b' ');
                status.extend(pending.bytes());
            } else if ruler && used + 18 < cols {
                // The keys of a command that is not complete have 11 columns before that.
                if !pending.is_empty() && used + 28 < cols {
                    status.resize(status.len() + cols - 28 - used, b' ');
                    status.extend(format!("{pending:<10}").bytes());
                } else {
                    status.resize(status.len() + cols - 18 - used, b' ');
                }
                // The byte of the line, and the column if it is another.
                let row = match self.editor.buffer.len() {
                    0 => 0,
                    _ => self.pos.row,
                };
                let (byte, column) = (self.pos.col + 1, cursor_x + 1);
                let location = match byte == column {
                    _ if line.is_empty() && !self.inserting => format!("{row},0-1"),
                    true => format!("{row},{byte}"),
                    false => format!("{row},{byte}-{column}"),
                };
                let progress = if self.end() <= height {
                    "All".into()
                } else if self.top == 1 {
                    "Top".into()
                } else if self.top + height > self.end() {
                    "Bot".into()
                } else {
                    format!("{:2}%", 100 * (self.top - 1) / (self.end() - height))
                };
                let _ = write!(status, "{location:<14.14}{progress}");
            }
        }
        if let Some(pos) = self.show_match.take() {
            if (self.top..self.top + height).contains(&pos.row) {
                let col = columns.column(self.line(pos.row), pos.col);
                if (left..left + available).contains(&col) {
                    cursor = (pos.row - self.top + 1, number + col - left + 1);
                }
            }
        }
        (lines, cursor.0, cursor.1)
    }
}
