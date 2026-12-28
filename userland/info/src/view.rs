//! What the reader's window shows: a page in rows, and the cursor in it.
use crate::{
    library::{Library, Place, Source},
    manual::{in_ascii, Manual, Page},
};
use std::{ops::Range, rc::Rc};

/// One row of the window: the bytes it holds, and how they look.
pub struct Row {
    pub bytes: Range<usize>,
    pub cells: Vec<u8>,
}

/// How a part of the text looks: a link, the one that RET follows, or a match of the search.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Link,
    Next,
    Match,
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

/// Break the text into rows. A line that is too long goes on in the next row,
/// after a backslash in the last column.
pub fn layout(text: &[u8], width: usize, plain: bool) -> Vec<Row> {
    let room = width.saturating_sub(1).max(1);
    let mut rows = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive(|&b| b == b'\n') {
        let content = line.strip_suffix(b"\n").unwrap_or(line);
        let mut row = Row {
            bytes: at..at,
            cells: Vec::new(),
        };
        let mut column = 0;
        for (c, bytes) in bu_locale::units(content) {
            let (mut look, mut wide) = shown(c, bytes, column, plain);
            if column + wide > room && column > 0 {
                row.cells.resize(row.cells.len() + room - column, b' ');
                row.cells.push(b'\\');
                let next = row.bytes.end;
                rows.push(std::mem::replace(
                    &mut row,
                    Row {
                        bytes: next..next,
                        cells: Vec::new(),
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
        row.bytes.end = at;
        rows.push(row);
    }
    if rows.is_empty() {
        rows.push(Row {
            bytes: 0..0,
            cells: Vec::new(),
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
    pub fn new(library: &Library, subject: Subject, width: usize) -> Self {
        let page = match &subject {
            Subject::Place(source) => Place {
                source: source.clone(),
                point: 0,
            }
            .page(library),
            Subject::Made { text, .. } => Page::new(text.clone(), false),
        };
        let rows = layout(&page.text, width, page.plain);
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

    /// The rows in the window, with these looks in them.
    pub fn painted(&self, height: usize, looks: &[(Range<usize>, Look)]) -> Vec<Vec<u8>> {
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
            let text = &self.page.text[row.bytes.clone()];
            for (c, bytes) in bu_locale::units(text.strip_suffix(b"\n").unwrap_or(text)) {
                let here = looks.iter().filter(|(part, _)| part.contains(&at));
                let new = here.fold(0, |all, (_, look)| all | 1 << *look as u8);
                if new != now {
                    out.extend_from_slice(b"\x1b[m");
                    for (look, code) in
                        [(Look::Link, b"4"), (Look::Next, b"1"), (Look::Match, b"7")]
                    {
                        if new & 1 << look as u8 != 0 {
                            out.extend([b"\x1b[", &code[..], b"m"].concat());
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
            // The backslash of a row that goes on, and the blanks before it.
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

    /// Move the window to have the point in it: by a row when that is enough,
    /// and otherwise with the point in the middle.
    pub fn show_point(&mut self, height: usize) {
        let row = self.row(self.point);
        if row + 1 == self.top {
            self.top = row;
        } else if row == self.top + height {
            self.top += 1;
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
