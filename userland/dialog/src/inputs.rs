//! inputbox, passwordbox, the forms, and editbox.
use crate::{
    answer::Said,
    config::Part,
    lists::draw_item_help,
    options::{Code, Common, Flag, Kind, Wanted},
    texts::{click_button, edit, first_seen, press_button},
    view::{End, Needs, Pane, Scroll, Set, View, Widget},
};
use bu_boxes::{
    text::{visible, width},
    Area, Field, Grid, Key, Style,
};

/// How a password looks: as nothing, or as a star for each character.
fn mark(hidden: bool, insecure: bool) -> Option<&'static str> {
    hidden.then_some(if insecure { "*" } else { "" })
}

/// Draw a field and its cursor. Returns the first character that is seen.
fn draw_field(
    grid: &mut Grid,
    (row, left, columns): (usize, usize, usize),
    style: Style,
    (field, first): (&Field, usize),
    mark: Option<&str>,
    has_keys: bool,
) -> usize {
    grid.fill(Area::new(row, left, 1, columns), style);
    let first = first_seen(field, first, columns, mark);
    let text = field.shown(first, columns, mark);
    grid.put_within(row, left, left + columns, style, &text);
    if has_keys && columns > 0 {
        let before: usize = field.columns(mark).take(first).sum();
        let at = field.cursor_column(mark) - before;
        grid.cursor = (row, left + at.min(columns - 1));
        grid.cursor_shown = true;
    }
    first
}

/// Tab over a field and the buttons. True if the field has the keys then.
pub fn step(pane: &mut Pane, has_keys: bool, back: bool) -> bool {
    let last = pane.buttons.len().saturating_sub(1);
    let edge = if back { 0 } else { last };
    match has_keys {
        true => {
            pane.buttons.at = last - edge;
            false
        }
        false if pane.buttons.at == edge => {
            pane.buttons.at = 0;
            true
        }
        false => {
            pane.buttons.step(!back);
            false
        }
    }
}

pub fn is_back(key: &Key) -> bool {
    matches!(key, Key::Modified(tab, 1) if **tab == Key::Byte(b'\t'))
}

pub struct Input {
    pane: Pane,
    pub field: Field,
    first: usize,
    hidden: bool,
    has_keys: bool,
    /// The columns of the text it starts with.
    given: usize,
}

impl Input {
    pub fn new(wanted: &Wanted, height: i64, columns: i64) -> Self {
        let common = &wanted.common;
        let pane = Pane::new(common, wanted.text(0), height, columns, Set::OkCancel);
        Self {
            has_keys: pane.buttons.visits_field(common),
            pane,
            field: Field::new(wanted.text(3)),
            given: width(&visible(wanted.text(3))),
            first: 0,
            hidden: wanted.kind == Kind::Password,
        }
    }

    /// Nothing but its own acceptance brings out a password.
    pub fn said(&self) -> Said {
        Said {
            is_secret: self.hidden,
            ..Said::text(self.field.bytes())
        }
    }

    fn row(&self) -> usize {
        self.pane.area.top + 2 + self.pane.text_rows
    }
}

impl Widget for Input {
    fn name(&self) -> &'static str {
        "inputbox"
    }

    fn arrange(&mut self, view: &View) {
        self.pane.arrange(
            view,
            Needs {
                rows: 7,
                columns: self.given.saturating_add(11).max(30),
                kept: 7,
                snug: false,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let area = self.pane.area;
        let columns = area.columns.saturating_sub(4);
        let frame = Area::new(self.row() - 1, area.left + 2, 3, columns);
        view.frame(grid, frame, Part::Border2, Part::Border);
        self.pane.draw_buttons(view, grid, true, !self.has_keys);
        let style = view.style(Part::InputBox);
        let mark = mark(self.hidden, view.is(Flag::Insecure));
        let place = (self.row(), area.left + 3, columns.saturating_sub(2));
        self.first = draw_field(
            grid,
            place,
            style,
            (&self.field, self.first),
            mark,
            self.has_keys,
        );
    }

    fn press(&mut self, view: &View, key: &Key) -> Option<End> {
        match key {
            Key::Byte(b'\t') | Key::Down => {
                self.has_keys = step(&mut self.pane, self.has_keys, false)
            }
            Key::Up => self.has_keys = step(&mut self.pane, self.has_keys, true),
            key if is_back(key) => self.has_keys = step(&mut self.pane, self.has_keys, true),
            Key::Enter => return self.pane.buttons.pressed(key),
            key if self.has_keys => {
                edit(&mut self.field, key, view.common.max_input);
            }
            Key::Right => self.has_keys = step(&mut self.pane, false, false),
            Key::Left => self.has_keys = step(&mut self.pane, false, true),
            key => return press_button(&mut self.pane, key),
        }
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        if row == self.row() && column > self.pane.area.left + 2 {
            self.has_keys = true;
            self.pane.buttons.at = 0;
        }
        click_button(&mut self.pane, row, column)
    }
}

/// A line of a form.
pub struct Entry {
    label: Vec<u8>,
    label_place: (usize, usize),
    pub field: Field,
    place: (usize, usize),
    columns: usize,
    /// The most bytes of it.
    most: usize,
    hidden: bool,
    fixed: bool,
    /// Whether its text is part of the answer. One that is shown without a length is not.
    told: bool,
    help: Vec<u8>,
    first: usize,
}

pub struct Form {
    pane: Pane,
    form_height: i64,
    pub entries: Vec<Entry>,
    at: usize,
    top: usize,
    frame: Area,
    has_keys: bool,
}

impl Form {
    pub fn new(wanted: &Wanted, sizes: [i64; 3]) -> Result<Self, String> {
        let common = &wanted.common;
        let what = format!("'--{}'", wanted.name());
        let mut entries = Vec::new();
        for group in wanted.groups() {
            let number = |at: usize| crate::options::number(&group[at], &what);
            let place = |row: i64, column: i64| {
                let from = |n: i64| usize::try_from(n - 1).unwrap_or(0).min(10_000);
                (from(row), from(column))
            };
            let mut field = Field::new(&group[3]);
            field.home();
            let (shown, most) = (number(6)?, number(7)?);
            let kind = if wanted.kind == Kind::MixedForm {
                number(8)?
            } else {
                0
            };
            let columns = match shown {
                0 => width(&visible(&group[3])),
                shown => usize::try_from(shown.unsigned_abs())
                    .unwrap_or(0)
                    .min(10_000),
            };
            entries.push(Entry {
                label: group[0].clone(),
                label_place: place(number(1)?, number(2)?),
                field,
                place: place(number(4)?, number(5)?),
                columns,
                most: usize::try_from(most)
                    .ok()
                    .filter(|m| *m > 0)
                    .unwrap_or(columns),
                hidden: wanted.kind == Kind::PasswordForm || kind & 1 != 0,
                fixed: shown <= 0 || kind & 2 != 0,
                told: shown > 0,
                help: match common.is(Flag::ItemHelp) {
                    true => group.last().cloned().unwrap_or_default(),
                    false => Vec::new(),
                },
                first: 0,
            });
        }
        let is_open = |e: &Entry| !e.fixed;
        let default = &common.default_item;
        let at = entries
            .iter()
            .position(|e| is_open(e) && !default.is_empty() && e.label == *default)
            .or_else(|| entries.iter().position(is_open));
        let pane = Pane::new(common, wanted.text(0), sizes[0], sizes[1], Set::OkCancel);
        Ok(Self {
            has_keys: at.is_some() && pane.buttons.visits_field(common),
            pane,
            form_height: sizes[2],
            at: at.unwrap_or(0),
            entries,
            top: 0,
            frame: Area::new(0, 0, 0, 0),
        })
    }

    /// What is in the fields. Unless the form was accepted, one that is hidden says nothing.
    pub fn said(&self, end: End) -> Said {
        let accepted = matches!(end, End::Button(Code::Ok | Code::Extra));
        let told = self.entries.iter().filter(|e| e.told);
        let word = |e: &Entry| match e.hidden && !accepted {
            true => Vec::new(),
            false => e.field.bytes(),
        };
        Said {
            item: self
                .entries
                .get(self.at)
                .map(|e| (e.label.clone(), e.help.clone())),
            words: told.map(word).collect(),
            renamed: None,
            is_secret: self.entries.iter().any(|e| e.hidden),
        }
    }

    /// The rows that the form has.
    fn rows(&self) -> usize {
        let row = |e: &Entry| e.place.0.max(e.label_place.0) + 1;
        self.entries.iter().map(row).max().unwrap_or(1)
    }

    fn reveal(&mut self) {
        let Some(entry) = self.entries.get(self.at) else {
            return;
        };
        let seen = self.frame.rows.saturating_sub(2).max(1);
        let row = entry.place.0;
        self.top = self.top.min(row).max((row + 1).saturating_sub(seen));
    }

    /// Go over so many fields, around the end if it is one and the whole form is seen.
    fn step(&mut self, count: usize, back: bool) {
        let open: Vec<_> = (0..self.entries.len())
            .filter(|&i| !self.entries[i].fixed)
            .collect();
        let Some(now) = open.iter().position(|&i| i == self.at) else {
            return;
        };
        let last = open.len() - 1;
        let wraps = self.rows() <= self.frame.rows.saturating_sub(2);
        let next = match (back, count) {
            (false, 1) if wraps => (now + 1) % open.len(),
            (true, 1) if wraps => (now + last) % open.len(),
            (false, count) => (now + count).min(last),
            (true, count) => now.saturating_sub(count),
        };
        self.at = open[next];
        self.entries[self.at].field.home();
        self.reveal();
    }
}

impl Widget for Form {
    fn name(&self) -> &'static str {
        if self.has_keys {
            "formfield"
        } else {
            "formbox"
        }
    }

    fn arrange(&mut self, view: &View) {
        let rows = self.rows();
        let list = match usize::try_from(self.form_height) {
            Ok(0) => rows,
            Ok(rows) => rows,
            Err(_) => view.stage.rows,
        };
        let right = |e: &Entry| {
            let label = e.label_place.1 + width(&visible(&e.label));
            label.max(e.place.1 + e.columns)
        };
        let columns = self.entries.iter().map(right).max().unwrap_or(0);
        self.pane.arrange(
            view,
            Needs {
                rows: list + 6,
                columns: (columns + 7).max(30),
                kept: 7,
                snug: false,
            },
        );
        let area = self.pane.area;
        let top = area.top + 1 + self.pane.text_rows;
        let room = area.bottom().saturating_sub(3).saturating_sub(top);
        self.frame = Area::new(
            top,
            area.left + 2,
            (list + 2).min(room),
            area.columns.saturating_sub(4),
        );
        self.top = 0;
        self.reveal();
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let (frame, inside) = (self.frame, self.frame.inside());
        grid.fill(frame, view.style(Part::MenuBox));
        view.frame(grid, frame, Part::MenuBoxBorder2, Part::MenuBoxBorder);
        self.pane
            .draw_buttons(view, grid, !self.has_keys, !self.has_keys);
        let rows = self.rows();
        for (i, entry) in self.entries.iter_mut().enumerate() {
            let place = |(row, column): (usize, usize)| {
                let row = row.checked_sub(self.top).filter(|row| *row < inside.rows)?;
                let left = (inside.left + column).min(inside.right());
                Some((inside.top + row, left))
            };
            if let Some((row, left)) = place(entry.label_place) {
                let style = view.style(Part::MenuBox);
                grid.put_within(row, left, inside.right(), style, &visible(&entry.label));
            }
            let Some((row, left)) = place(entry.place) else {
                continue;
            };
            let has_keys = self.has_keys && i == self.at;
            let mark = mark(entry.hidden, view.is(Flag::Insecure));
            let part = match (entry.fixed, i == self.at) {
                // A field that shows nothing does not say how long it is.
                _ if mark == Some("") => Part::Dialog,
                (true, _) => Part::FormReadOnly,
                (_, true) => Part::FormActiveText,
                _ => Part::FormText,
            };
            let columns = entry.columns.min(inside.right() - left);
            let what = (&entry.field, entry.first);
            entry.first = draw_field(
                grid,
                (row, left, columns),
                view.style(part),
                what,
                mark,
                has_keys,
            );
        }
        let scroll = Scroll {
            top: self.top,
            // One row more than those that are seen, as in the reference.
            seen: inside.rows + 1,
            all: rows,
        };
        scroll.draw(view, grid, frame, 6);
        if let Some(entry) = self.entries.get(self.at).filter(|_| self.has_keys) {
            draw_item_help(view, grid, &entry.help);
        }
    }

    fn press(&mut self, view: &View, key: &Key) -> Option<End> {
        let page = self.frame.rows.saturating_sub(3).max(2);
        match key {
            Key::Up | Key::Byte(16) => self.step(1, true),
            Key::Down | Key::Byte(14) => self.step(1, false),
            Key::PageUp => self.step(page, true),
            Key::PageDown => self.step(page, false),
            Key::Byte(b'\t') => self.has_keys = step(&mut self.pane, self.has_keys, false),
            key if is_back(key) => self.has_keys = step(&mut self.pane, self.has_keys, true),
            Key::Enter => return self.pane.buttons.pressed(key),
            key if self.has_keys => {
                let entry = self.entries.get_mut(self.at)?;
                edit(&mut entry.field, key, entry.most.min(view.common.max_input));
            }
            key => return press_button(&mut self.pane, key),
        }
        // Without a field to edit, the buttons keep the keys.
        self.has_keys &= self.entries.iter().any(|e| !e.fixed);
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        let inside = self.frame.inside();
        if inside.contains(row, column) {
            let place = (self.top + row - inside.top, column - inside.left);
            let hit = self.entries.iter().position(|e| {
                let columns = e.place.1..e.place.1 + e.columns;
                !e.fixed && e.place.0 == place.0 && columns.contains(&place.1)
            });
            if let Some(hit) = hit {
                (self.at, self.has_keys) = (hit, true);
                self.pane.buttons.at = 0;
            }
            return None;
        }
        click_button(&mut self.pane, row, column)
    }
}

/// editbox: a text of many lines.
pub struct Edit {
    pane: Pane,
    pub lines: Vec<Field>,
    at: usize,
    top: usize,
    has_keys: bool,
}

impl Edit {
    pub fn new(common: &Common, text: &[u8], height: i64, width: i64) -> Self {
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        let field = |line| Field::with_tabs(line, 8);
        let mut lines: Vec<_> = text.split(|&b| b == b'\n').map(field).collect();
        lines.iter_mut().for_each(Field::home);
        let pane = Pane::new(common, b"", height, width, Set::OkCancel);
        Self {
            has_keys: pane.buttons.visits_field(common),
            pane,
            lines,
            at: 0,
            top: 0,
        }
    }

    /// Its lines. The last one ends too.
    pub fn said(&self) -> Said {
        Said {
            words: self.lines.iter().map(Field::bytes).collect(),
            ..Said::default()
        }
    }

    fn inside(&self) -> Area {
        let area = self.pane.area;
        let rows = area.rows.saturating_sub(4);
        Area::new(
            area.top + 1,
            area.left + 2,
            rows,
            area.columns.saturating_sub(4),
        )
        .inside()
    }

    /// Go to another line, to the same column if it has it.
    fn move_to(&mut self, line: usize) {
        let position = self.lines[self.at].position();
        self.at = line.min(self.lines.len() - 1);
        let field = &mut self.lines[self.at];
        field.home();
        (0..position).for_each(|_| field.right());
        self.reveal();
    }

    fn reveal(&mut self) {
        let seen = self.inside().rows.max(1);
        self.top = self
            .top
            .min(self.at)
            .max((self.at + 1).saturating_sub(seen));
    }

    /// Two lines become one, with the cursor between them.
    fn join(&mut self, first: usize) {
        let next = self.lines.remove(first + 1).bytes();
        self.at = first;
        let field = &mut self.lines[first];
        field.end();
        let position = field.position();
        field.insert(&next);
        field.home();
        (0..position).for_each(|_| field.right());
    }

    fn split(&mut self) {
        let field = &mut self.lines[self.at];
        let mut next = field.clone();
        next.cut_start();
        field.cut_end();
        self.lines.insert(self.at + 1, next);
        self.at += 1;
    }

    fn all(&self) -> usize {
        self.lines.iter().map(|l| l.bytes().len() + 1).sum()
    }
}

impl Widget for Edit {
    fn name(&self) -> &'static str {
        if self.has_keys {
            "editbox2"
        } else {
            "editbox"
        }
    }

    fn arrange(&mut self, view: &View) {
        let widest = self
            .lines
            .iter()
            .map(|l| l.columns(None).sum::<usize>())
            .max();
        let (_, rows) = Pane::room(view);
        self.pane.arrange(
            view,
            Needs {
                rows: rows.saturating_sub(2),
                columns: (widest.unwrap_or(0) + 7).max(view.stage.columns * 4 / 5),
                kept: 6,
                snug: true,
            },
        );
        self.reveal();
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let inside = self.inside();
        let frame = Area::new(
            inside.top - 1,
            inside.left - 1,
            inside.rows + 2,
            inside.columns + 2,
        );
        view.frame(grid, frame, Part::Border2, Part::Border);
        self.pane
            .draw_buttons(view, grid, !self.has_keys, !self.has_keys);
        for row in 0..inside.rows {
            let place = (inside.top + row, inside.left, inside.columns);
            let line = self.top + row;
            let Some(field) = self.lines.get(line) else {
                break;
            };
            let is_active = line == self.at;
            let has_keys = is_active && self.has_keys;
            let style = view.style(if has_keys {
                Part::FormActiveText
            } else {
                Part::FormText
            });
            grid.fill(Area::new(place.0, place.1, 1, place.2), style);
            // The cursor has a column behind a long line.
            let place = (place.0, place.1, place.2.saturating_sub(1));
            draw_field(grid, place, style, (field, 0), None, has_keys);
        }
        let scroll = Scroll {
            top: self.top,
            seen: inside.rows,
            all: self.lines.len(),
        };
        scroll.draw(view, grid, frame, 5);
    }

    fn press(&mut self, view: &View, key: &Key) -> Option<End> {
        match key {
            Key::Byte(b'\t') => {
                self.has_keys = step(&mut self.pane, self.has_keys, false);
                return None;
            }
            key if is_back(key) => {
                self.has_keys = step(&mut self.pane, self.has_keys, true);
                return None;
            }
            // A blank presses the button that it is on, also where Enter means OK.
            Key::Byte(b' ') if !self.has_keys => return Some(self.pane.buttons.end()),
            key if !self.has_keys => return press_button(&mut self.pane, key),
            _ => {}
        }
        let (at, page) = (self.at, self.inside().rows.max(1));
        // The answer has a limit, as any other, and so has a line that is typed. What was longer
        // before stays whole.
        let room = view
            .common
            .max_input
            .max(1 << 20)
            .saturating_sub(self.all());
        let is_last = at + 1 == self.lines.len();
        let field = &mut self.lines[at];
        match key {
            Key::Up | Key::Byte(16) => self.move_to(at.saturating_sub(1)),
            Key::Down | Key::Byte(14) => self.move_to(at + 1),
            Key::PageUp => self.move_to(at.saturating_sub(page)),
            Key::PageDown => self.move_to(at + page),
            Key::Enter if room > 0 => self.split(),
            Key::Backspace | Key::Byte(8) if field.position() == 0 => {
                if at > 0 {
                    self.join(at - 1);
                }
            }
            Key::Delete if field.position() == field.len() => {
                if !is_last {
                    self.join(at);
                }
            }
            Key::Left if field.position() == 0 && at > 0 => {
                self.at -= 1;
                self.lines[self.at].end();
            }
            Key::Right if field.position() == field.len() && !is_last => {
                self.at += 1;
                self.lines[self.at].home();
            }
            key => {
                let most = field.bytes().len() + room;
                edit(field, key, most.min(view.common.max_input));
            }
        }
        self.reveal();
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        let inside = self.inside();
        if inside.contains(row, column) {
            self.has_keys = true;
            self.pane.buttons.at = 0;
            let line = (self.top + row - inside.top).min(self.lines.len() - 1);
            self.at = line;
            self.reveal();
            return None;
        }
        click_button(&mut self.pane, row, column)
    }
}
