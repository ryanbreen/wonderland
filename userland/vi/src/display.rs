//! Horizontal scrolling keeps a long line and its cursor together.
//! Number field and ruler placement follow the vi and view captures.
use crate::edit::Visual;
use crate::motion::{next, Pos, Shape};
use bu_bytes::{ByteSlice, Unit};
use bu_lines::{coded, Columns, Pattern};
use std::io::Write;

const PLAIN: Columns = Columns {
    tabstop: 8,
    list: false,
};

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

fn render(
    columns: Columns,
    out: &mut Vec<u8>,
    line: &[u8],
    left: usize,
    cols: usize,
    mark: impl Fn(usize, usize, usize) -> Mark,
) {
    let mut col: usize = 0;
    let mut shown = Mark::None;
    let right = left.saturating_add(cols);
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
        match u {
            Unit::Scalar('\t') if !columns.list => out.resize(out.len() + n, b' '),
            // ASCII caret notation.
            Unit::Scalar(c) if c.is_ascii_control() => out.extend([b'^', c as u8 ^ 0x40]),
            _ => out.extend_from_slice(&line[i..i + u.width()]),
        }
        col = end;
    }
    out.extend_from_slice(shown.off());
    if columns.list && (left..right).contains(&col) {
        out.push(b'$');
    }
}

impl Visual {
    /// The mode, as showmode shows it, and the register that a macro goes to.
    fn mode(&self) -> String {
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
        let matches = |row: usize| {
            let buffer = &self.editor.buffer;
            let line = buffer.line(row).unwrap_or_default();
            let mut found = Vec::new();
            let mut at = 0;
            while let Ok(Some(hit)) = re.find_from(buffer, row, at) {
                let span = Pattern::span(&hit, line);
                if hit.from().row == row && (all || Pos::new(row, span.start) == here) {
                    found.push((span.start, span.end));
                }
                at = span.end.max(next(line, span.start));
                if at >= line.len() {
                    break;
                }
            }
            found
        };
        (self.top..self.top + height).map(matches).collect()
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
        self.search_with(&re, self.pos, self.asking == Some(b'?'), false, 1)
            .ok()
    }

    pub(crate) fn columns(&self) -> Columns {
        let tabstop = self.editor.num("tabstop");
        Columns {
            tabstop: if tabstop == 0 { PLAIN.tabstop } else { tabstop },
            list: self.editor.flag("list"),
        }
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
        let number = if numbered || relative {
            (self.end().to_string().len().max(3) + 1).min(cols - 1)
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
        let last = x.saturating_add(cursor_width - 1);
        let cursor_x = if self.inserting { x } else { last };
        let left = last.saturating_sub(available - 1).min(cursor_x);
        let mut cursor = (here.row - self.top + 1, number + (cursor_x - left) + 1);
        let block = self.block();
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
            if text.is_empty() && selected(0, 0, 1) && !columns.list {
                out.extend_from_slice(b"\x1b[7m \x1b[27m")
            }
            let matched = found.get(i).map_or(&[][..], Vec::as_slice);
            render(columns, out, text, left, available, |i, col, cells| {
                if selected(i, col, cells) {
                    Mark::Selected
                } else if matched.iter().any(|&(from, to)| (from..to).contains(&i)) {
                    Mark::Match
                } else {
                    Mark::None
                }
            });
        }
        let status = &mut lines[rows - 1];
        if let Some(c) = self.asking {
            status.clear();
            let column = PLAIN.width(self.prompt.before_cursor()) + 1;
            let shift = (column + 1).saturating_sub(cols);
            let mut text = vec![c];
            text.extend_from_slice(self.prompt.line());
            render(PLAIN, status, &text, shift, cols, |_, _, _| Mark::None);
            cursor = (rows, column - shift + 1);
        } else if let Some((.., replacement)) = self.editor.question() {
            let text = [b"replace with ", replacement, b" (y/n/a/q/l/^E/^Y)?"].concat();
            status.clear();
            render(PLAIN, status, &text, 0, cols, |_, _, _| Mark::None);
            cursor = (rows, PLAIN.width(&text).min(cols - 1) + 1);
        } else if rows > 1 {
            let mode = self.mode();
            let msg: &[u8] = if !self.message.is_empty() {
                &self.message
            } else if !mode.is_empty() {
                mode.as_bytes()
            } else if self.editor.readonly() && self.editor.buffer.modified() {
                b"[Readonly] [Modified]"
            } else if self.editor.readonly() {
                b"[Readonly]"
            } else if self.editor.buffer.modified() {
                b"[Modified]"
            } else {
                b""
            };
            render(PLAIN, status, msg, 0, cols, |_, _, _| Mark::None);
            // view/suite readonly: reserve 18 columns for position and progress.
            let used = PLAIN.width(status);
            if used + 18 < cols {
                status.resize(status.len() + cols - 18 - used, b' ');
                let location = format!(
                    "{},{}",
                    self.pos.row,
                    line[..self.pos.col].units().count() + 1
                );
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
