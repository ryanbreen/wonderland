//! What the reader's window shows: a page in rows, and the cursor in it.
use crate::{
    library::{Library, Place, Source},
    manual::{in_ascii, Manual, Page},
};
use std::{ops::Range, rc::Rc};

/// One row of the window: the bytes it holds, and how they look.
#[derive(Clone)]
pub struct Row {
    pub bytes: Range<usize>,
    pub cells: Vec<u8>,
    /// Where the bytes end that show. A line that is cut has more.
    seen: usize,
}

/// How a part of the text looks: a match of the search, a link, or the one that RET follows.
/// The codes of a later one count more.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Match,
    Link,
    Next,
}

/// How a character looks in a column, in ASCII if the page is `plain`, and its width.
pub fn shown(c: char, bytes: &[u8], column: usize, plain: bool) -> (Vec<u8>, usize) {
    match c {
        '\t' => {
            let width = 8 - column % 8;
            (vec![b' '; width], width)
        }
        '\0'..='\x1f' | '\x7f' => (vec![b'^', c as u8 ^ 0x40], 2),
        _ if plain => {
            let form = in_ascii(c, bytes);
            let width = form.len();
            (form, width)
        }
        _ => match bu_locale::wcwidth(c) {
            width @ 0.. => (bytes.to_vec(), width as usize),
            _ => (b"?".to_vec(), 1),
        },
    }
}

/// Break the text into rows. A line that is too long goes on in the next row, after a backslash
/// in the last column, or is `cut`, with a dollar sign there.
pub fn layout(text: &[u8], width: usize, plain: bool, cut: bool) -> Vec<Row> {
    let room = width.saturating_sub(1).max(1);
    let mut rows = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive(|&b| b == b'\n') {
        let content = line.strip_suffix(b"\n").unwrap_or(line);
        let mut row = Row {
            bytes: at..at,
            cells: Vec::new(),
            seen: 0,
        };
        let mut column = 0;
        for (c, bytes) in bu_locale::units(content) {
            let (mut look, mut wide) = shown(c, bytes, column, plain);
            if column + wide > room && column > 0 {
                row.cells.resize(row.cells.len() + room - column, b' ');
                if cut {
                    row.cells.push(b'$');
                    break;
                }
                row.cells.push(b'\\');
                row.seen = row.bytes.end;
                let next = row.bytes.end;
                rows.push(std::mem::replace(
                    &mut row,
                    Row {
                        bytes: next..next,
                        cells: Vec::new(),
                        seen: 0,
                    },
                ));
                column = 0;
                (look, wide) = shown(c, bytes, 0, plain);
            }
            row.cells.extend(look);
            row.bytes.end += bytes.len();
            column += wide;
        }
        at += line.len();
        row.seen = row.bytes.end;
        row.bytes.end = at;
        rows.push(row);
    }
    if rows.is_empty() {
        rows.push(Row {
            bytes: 0..0,
            cells: Vec::new(),
            seen: 0,
        });
    }
    rows
}

/// What a window shows: a node, or a page that the reader wrote.
#[derive(Clone)]
pub enum Subject {
    Place(Source),
    Made {
        title: String,
        text: Vec<u8>,
        manual: Option<Rc<Manual>>,
    },
}

#[derive(Clone)]
pub struct View {
    pub subject: Subject,
    pub page: Page,
    pub rows: Vec<Row>,
    /// The first row in the window.
    pub top: usize,
    /// The byte under the cursor.
    pub point: usize,
}

/// The part of a line that fits, without splitting a character.
pub fn clipped(line: &[u8], width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut column = 0;
    for (c, bytes) in bu_locale::units(line) {
        let (look, wide) = shown(c, bytes, column, false);
        if column + wide > width {
            break;
        }
        column += wide;
        out.extend(look);
    }
    out
}

/// The columns that a line takes, from the first one on.
pub fn columns(line: &[u8], plain: bool) -> usize {
    let units = bu_locale::units(line);
    units.fold(0, |column, (c, bytes)| {
        column + shown(c, bytes, column, plain).1
    })
}

impl View {
    pub fn new(library: &Library, subject: Subject, width: usize, cut: bool) -> Self {
        let page = match &subject {
            Subject::Place(source) => Place {
                source: source.clone(),
                point: 0,
            }
            .page(library),
            // A whole file has no header line, and its menus are those of its nodes.
            Subject::Made { text, title, .. } if title.ends_with(")*") => Page::whole(text.clone()),
            Subject::Made { text, .. } => Page::new(text.clone(), false),
        };
        let rows = layout(&page.text, width, page.plain, cut);
        Self {
            subject,
            page,
            rows,
            top: 0,
            point: 0,
        }
    }

    pub fn manual(&self) -> Option<&Rc<Manual>> {
        match &self.subject {
            Subject::Place(Source::Node(manual, _)) => Some(manual),
            Subject::Made { manual, .. } => manual.as_ref(),
            Subject::Place(Source::Directory) => None,
        }
    }

    pub fn node(&self) -> Option<(&Rc<Manual>, usize)> {
        match &self.subject {
            Subject::Place(Source::Node(manual, node)) => Some((manual, *node)),
            _ => None,
        }
    }

    pub fn title(&self) -> String {
        match &self.subject {
            Subject::Place(Source::Directory) => "(dir)Top".into(),
            Subject::Place(Source::Node(manual, node)) => {
                format!("({}){}", manual.short_name(), manual.nodes[*node].name)
            }
            Subject::Made { title, .. } => title.clone(),
        }
    }

    /// The bytes in the window.
    pub fn window(&self, height: usize) -> Range<usize> {
        let end = (self.top + height).min(self.rows.len()) - 1;
        self.rows[self.top].bytes.start..self.rows[end].bytes.end
    }

    /// The rows in the window, with these looks in them. `codes` has those for a match, a link,
    /// and the link that RET follows.
    pub fn painted(
        &self,
        height: usize,
        looks: &[(Range<usize>, Look)],
        codes: [&str; 3],
    ) -> Vec<Vec<u8>> {
        let rows = self.rows.iter().skip(self.top).take(height);
        rows.map(|row| {
            let meets = |(part, _): &&(Range<usize>, Look)| {
                part.start < row.bytes.end && row.bytes.start < part.end
            };
            let looks: Vec<_> = looks.iter().filter(meets).collect();
            if looks.is_empty() {
                return row.cells.clone();
            }
            let mut out = Vec::new();
            let (mut now, mut column, mut at, mut used) = (0, 0, row.bytes.start, 0);
            let text = &self.page.text[row.bytes.start..row.seen];
            for (c, bytes) in bu_locale::units(text) {
                let here = looks.iter().filter(|(part, _)| part.contains(&at));
                let new = here.fold(0, |all, (_, look)| all | 1 << *look as u8);
                if new != now {
                    out.extend_from_slice(b"\x1b[m");
                    for (look, code) in codes.iter().enumerate() {
                        if new & 1 << look != 0 && !code.is_empty() {
                            out.extend([b"\x1b[", code.as_bytes(), b"m"].concat());
                        }
                    }
                    now = new;
                }
                let (cells, wide) = shown(c, bytes, column, self.page.plain);
                used += cells.len();
                out.extend(cells);
                column += wide;
                at += bytes.len();
            }
            if now != 0 {
                out.extend_from_slice(b"\x1b[m");
            }
            // The sign at the end of a line that does not fit, and the blanks before it.
            out.extend_from_slice(&row.cells[used..]);
            out
        })
        .collect()
    }

    pub fn row(&self, point: usize) -> usize {
        self.rows
            .partition_point(|row| row.bytes.start <= point)
            .saturating_sub(1)
    }

    pub fn column(&self) -> usize {
        let start = self.rows[self.row(self.point)].bytes.start;
        let before = &self.page.text[start..self.point.max(start)];
        columns(before, self.page.plain)
    }

    /// Move the point to the start of a row that is in the window.
    pub fn keep_point(&mut self, height: usize) {
        let row = self.row(self.point);
        let last = (self.top + height).min(self.rows.len()) - 1;
        if row < self.top {
            self.point = self.rows[self.top].bytes.start;
        } else if row > last {
            self.point = self.rows[last].bytes.start;
        }
    }

    /// Move the window to have the point in it: by `step` rows when that is enough,
    /// and otherwise with the point in the middle.
    pub fn show_point(&mut self, height: usize, step: usize) {
        let row = self.row(self.point);
        let end = self.top + height;
        if row < self.top && row.saturating_add(step) >= self.top {
            self.top = self.top.saturating_sub(step);
        } else if row >= end && row < end.saturating_add(step) {
            self.top = self.top.saturating_add(step).min(row);
        } else {
            self.center_point(height);
        }
    }

    /// Put the cursor's row in the middle, unless the window has it.
    pub fn center_point(&mut self, height: usize) {
        let row = self.row(self.point);
        if !(self.top..self.top + height).contains(&row) {
            self.top = row.saturating_sub((height - 1) / 2);
        }
    }

    pub fn step(&self, from: usize, forward: bool) -> Option<usize> {
        let text = &self.page.text;
        if forward {
            let unit = bu_locale::units(&text[from..]).next()?;
            Some(from + unit.1.len()).filter(|&to| to < text.len())
        } else {
            // A character has at most four bytes.
            let near = from.saturating_sub(4);
            let start = (near..from)
                .find(|&i| text[i] & 0xc0 != 0x80)
                .unwrap_or(near);
            let unit = bu_locale::units(&text[start..from]).last()?;
            Some(from - unit.1.len())
        }
    }
}
