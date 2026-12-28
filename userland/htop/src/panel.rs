//! A list that scrolls: the processes, a menu, a page of text, or a part of the setup screen.
use crate::cells::{Grid, Line, Style};
use bu_screen::Key;

#[derive(Clone, Copy, Default, Debug)]
pub struct Rect {
    pub row: usize,
    pub col: usize,
    pub rows: usize,
    pub cols: usize,
}
impl Rect {
    pub fn holds(&self, row: usize, col: usize) -> bool {
        (self.row..self.row + self.rows).contains(&row)
            && (self.col..self.col + self.cols).contains(&col)
    }
}

/// Where a list is: the item under the bar, the first one in view, and the characters that are
/// out of view on the left.
#[derive(Clone, Copy, Default, Debug)]
pub struct Place {
    pub selected: usize,
    pub top: usize,
    pub left: usize,
}
/// How far the arrows move a list to the side. Linux's console draws fast, and Debian's goes
/// further there.
fn sideways() -> usize {
    static CONSOLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match CONSOLE.get_or_init(|| std::env::var_os("TERM").is_some_and(|t| t == "linux")) {
        true => 20,
        false => 5,
    }
}

impl Place {
    /// Keep the bar on an item, and in view.
    pub fn fit(&mut self, count: usize, rows: usize) {
        self.selected = self.selected.min(count.saturating_sub(1));
        self.top = self.top.min(count.saturating_sub(rows));
        if self.selected < self.top {
            self.top = self.selected;
        } else if rows > 0 && self.selected >= self.top + rows {
            self.top = self.selected + 1 - rows;
        }
    }
    /// Move by a key, if it is one that moves.
    pub fn key(&mut self, key: &Key, count: usize, rows: usize) -> bool {
        let last = count.saturating_sub(1);
        match key {
            Key::Up | Key::Byte(0x10) => self.selected = self.selected.saturating_sub(1),
            Key::Down | Key::Byte(0x0e) => self.selected = (self.selected + 1).min(last),
            Key::PageUp => self.jump(true, rows.max(1), count, rows),
            Key::PageDown => self.jump(false, rows.max(1), count, rows),
            Key::Home => self.selected = 0,
            Key::End => self.selected = last,
            Key::Left | Key::Byte(0x02) => self.left = self.left.saturating_sub(sideways()),
            Key::Right | Key::Byte(0x06) => self.left += sideways(),
            Key::Byte(b'^' | 0x01) => self.left = 0,
            _ => return false,
        }
        true
    }
    pub fn wheel(&mut self, up: bool, count: usize, rows: usize) {
        const LINES: usize = 10;
        self.jump(up, LINES, count, rows);
    }
    /// Move the bar and the list below it. The list stops two lines before its end, as that
    /// of Debian does, unless the bar goes further.
    fn jump(&mut self, up: bool, lines: usize, count: usize, rows: usize) {
        if up {
            self.top = self.top.saturating_sub(lines);
            self.selected = self.selected.saturating_sub(lines);
        } else {
            self.top = (self.top + lines).min(count.saturating_sub(rows + 2));
            self.selected = (self.selected + lines).min(count.saturating_sub(1));
        }
    }
}

/// The line that is drawn over by the bar gets its look, and so does the room after it.
pub fn row(grid: &mut Grid, row: usize, rect: Rect, line: &Line, left: usize, bar: Option<Style>) {
    let end = rect.col + rect.cols;
    match bar {
        None => drop(grid.line(row, rect.col, end, line, left)),
        Some(style) => {
            let mut line = line.clone();
            line.paint(0, line.0.len(), style);
            let col = grid.line(row, rect.col, end, &line, left);
            grid.fill(row, col, end, ' ', style);
        }
    }
}

/// A list of its own lines, with a title.
#[derive(Default)]
pub struct Panel {
    pub title: String,
    pub items: Vec<Line>,
    pub place: Place,
}
impl Panel {
    /// The rows that its items have.
    fn rows(rect: Rect) -> usize {
        rect.rows.saturating_sub(1)
    }
    pub fn draw(&mut self, grid: &mut Grid, rect: Rect, title: Style, bar: Style) {
        let end = rect.col + rect.cols;
        let col = grid.text(rect.row, rect.col, end, &self.title, title);
        grid.fill(rect.row, col, end, ' ', title);
        let rows = Self::rows(rect);
        self.place.fit(self.items.len(), rows);
        let items = self
            .items
            .iter()
            .enumerate()
            .skip(self.place.top)
            .take(rows);
        for (n, line) in items {
            let bar = (n == self.place.selected).then_some(bar);
            row(
                grid,
                rect.row + 1 + n - self.place.top,
                rect,
                line,
                self.place.left,
                bar,
            );
        }
    }
    pub fn key(&mut self, key: &Key, rect: Rect) -> bool {
        self.place.key(key, self.items.len(), Self::rows(rect))
    }
    pub fn wheel(&mut self, up: bool, rect: Rect) {
        self.place.wheel(up, self.items.len(), Self::rows(rect));
    }
    /// Go to the first item that starts with what is typed. False when the key is no text.
    pub fn type_name(&mut self, typed: &mut String, key: &Key) -> bool {
        match key {
            Key::Backspace => drop(typed.pop()),
            Key::Byte(b @ b' '..=b'~') => {
                typed.push(*b as char);
                if !self.find_name(typed) {
                    typed.drain(..typed.len() - 1);
                    self.find_name(typed);
                }
            }
            _ => return false,
        }
        true
    }
    fn find_name(&mut self, typed: &str) -> bool {
        let wanted = typed.trim_start().to_lowercase();
        let found = self.items.iter().position(|line| {
            let text = line.text().trim_start().to_lowercase();
            text.starts_with(&wanted)
        });
        found.map(|n| self.place.selected = n).is_some()
    }
    /// The item in a row of the screen.
    pub fn at(&self, row: usize, rect: Rect) -> Option<usize> {
        let item = row.checked_sub(rect.row + 1)? + self.place.top;
        (row < rect.row + rect.rows && item < self.items.len()).then_some(item)
    }
}
