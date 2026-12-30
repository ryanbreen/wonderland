//! Where the parts of a box are, and how they are drawn. The places are those of the recordings
//! of the reference.
use crate::{
    look::{Look, Part},
    options::{Kind, Wanted},
};
use bu_boxes::{
    text::{cut, lines, visible, width, wrap},
    Area, Field, Grid, Style,
};

const UP: &str = "\u{2191}";
const DOWN: &str = "\u{2193}";
const THUMB: &str = "\u{25ae}";
const TRACK: &str = "\u{2592}";

/// What keys go to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Text,
    Field,
    List,
    /// The first or the second button.
    Button(usize),
}

pub struct Row {
    pub tag: Vec<u8>,
    tag_shown: String,
    text_shown: String,
    pub on: bool,
}

pub struct Page {
    pub kind: Kind,
    paragraphs: Vec<String>,
    title: String,
    backtitle: String,
    buttons: Vec<String>,
    full: bool,
    no_tags: bool,
    no_items: bool,
    top_left: bool,
    scrolls: bool,
    asked: (usize, usize, usize),
    pub rows: Vec<Row>,
    pub field: Field,
    /// The first character of the field that is seen.
    first: usize,
    pub percent: usize,
    pub focus: Focus,
    /// The first line of the text that is seen.
    pub top: usize,
    pub selected: usize,
    /// The first row of the list that is seen.
    pub list_top: usize,
    /// A button with a frame that was pressed stays down.
    pub pressed: bool,
    pub place: Place,
}

#[derive(Clone, Default)]
pub struct Place {
    area: Option<Area>,
    lines: Vec<String>,
    /// How many lines of the text are seen.
    pub text_rows: usize,
    pub list_rows: usize,
    bar: bool,
}

impl Page {
    pub fn new(wanted: Wanted, text: &[u8]) -> Self {
        let mut buttons = match wanted.kind {
            Kind::Info | Kind::Gauge => Vec::new(),
            Kind::YesNo => vec![first_line(&wanted.yes), first_line(&wanted.no)],
            _ => vec![first_line(&wanted.ok), first_line(&wanted.cancel)],
        };
        let alone = matches!(wanted.kind, Kind::Message | Kind::File)
            || wanted.no_cancel && wanted.kind != Kind::YesNo;
        if alone {
            buttons.truncate(1);
        }
        let rows: Vec<_> = wanted
            .items
            .into_iter()
            .map(|item| Row {
                tag_shown: first_line(&item.tag),
                text_shown: first_line(&item.text),
                tag: item.tag,
                on: item.on,
            })
            .collect();
        let selected = match (wanted.kind, wanted.default_item) {
            (Kind::Menu, Some(tag)) => rows.iter().position(|r| r.tag == tag).unwrap_or(0),
            _ => 0,
        };
        // The text can say \n for a line feed. In a file, it says just that.
        let paragraphs = match wanted.kind {
            Kind::File => lines(text),
            _ => lines(&unescape(text)),
        };
        let mut page = Self {
            kind: wanted.kind,
            paragraphs,
            title: first_line(&wanted.title),
            backtitle: first_line(&wanted.backtitle),
            buttons,
            full: wanted.full_buttons,
            no_tags: wanted.no_tags && !wanted.no_items,
            no_items: wanted.no_items,
            top_left: wanted.top_left,
            scrolls: wanted.scroll,
            asked: (wanted.height, wanted.width, wanted.list_height),
            rows,
            field: Field::new(&wanted.init),
            first: 0,
            percent: wanted.percent,
            focus: Focus::Text,
            top: 0,
            selected,
            list_top: 0,
            pressed: false,
            place: Place::default(),
        };
        page.focus = page.order()[0];
        if wanted.default_no && page.kind == Kind::YesNo {
            page.focus = Focus::Button(1);
        }
        page
    }

    #[cfg(test)]
    pub fn area(&self) -> Option<Area> {
        self.place.area
    }

    pub fn set_text(&mut self, text: &[u8]) {
        self.paragraphs = lines(&unescape(text));
    }

    /// Keep the size of the box for other texts.
    pub fn keep_size(&mut self) {
        if let Some(area) = self.place.area {
            (self.asked.0, self.asked.1) = (area.rows, area.columns);
        }
    }

    /// The parts that keys can go to, as Tab goes through them.
    pub fn order(&self) -> Vec<Focus> {
        let text = (self.scrolls || self.place.bar) && !self.buttons.is_empty();
        let mut order = Vec::new();
        order.extend(text.then_some(Focus::Text));
        match self.kind {
            Kind::Input | Kind::Password => order.push(Focus::Field),
            Kind::Menu | Kind::Checklist | Kind::Radiolist => order.push(Focus::List),
            _ => {}
        }
        order.extend((0..self.buttons.len()).map(Focus::Button));
        if order.is_empty() {
            order.push(Focus::Text);
        }
        order
    }

    fn is_list(&self) -> bool {
        matches!(self.kind, Kind::Menu | Kind::Checklist | Kind::Radiolist)
    }
    fn tag_columns(&self) -> usize {
        let widest = self.rows.iter().map(|r| width(&r.tag_shown)).max();
        if self.no_tags {
            0
        } else {
            widest.unwrap_or(0)
        }
    }
    fn item_columns(&self) -> usize {
        let widest = self.rows.iter().map(|r| width(&r.text_shown)).max();
        if self.no_items {
            0
        } else {
            widest.unwrap_or(0)
        }
    }
    /// The columns of a row of the list that are in its color.
    fn row_columns(&self) -> usize {
        let (tag, item) = (self.tag_columns(), self.item_columns());
        match (self.kind, self.no_tags, self.no_items) {
            (Kind::Menu, true, _) => item.max(5),
            (Kind::Menu, _, true) => {
                let is_scrolled = self.rows.len() > self.place.list_rows;
                (tag + if is_scrolled { 3 } else { 1 }).max(5)
            }
            (Kind::Menu, ..) => (tag + 1 + item).max(5),
            (_, true, _) => 4 + item,
            _ => 4 + tag + 2 + item,
        }
    }

    /// The rows that a box needs beside those of its text and its list.
    fn extra(&self) -> usize {
        let extra = match self.kind {
            Kind::Info => 4,
            Kind::Message | Kind::YesNo | Kind::File | Kind::Gauge => 6,
            _ => 7,
        };
        extra + 2 * usize::from(self.full && !self.buttons.is_empty())
    }

    fn wrapped(&self, columns: usize) -> Vec<String> {
        let wrapped = self.paragraphs.iter().flat_map(|line| wrap(line, columns));
        let lines: Vec<_> = wrapped.collect();
        match &lines[..] {
            [only] if only.is_empty() => Vec::new(),
            _ => lines,
        }
    }

    /// Find the size of the box, and its place on a screen of this size.
    pub fn arrange(&mut self, rows: usize, columns: usize) {
        let (height, wide, list) = self.asked;
        let automatic = height == 0 || wide == 0 || self.is_list() && list == 0;
        let (mut height, mut wide, mut list_rows) = (height, wide, list);
        if automatic {
            list_rows = self.rows.len();
        }
        let extra = self.extra();
        let mut bar = self.scrolls;
        if automatic {
            let longest = self.paragraphs.iter().map(|l| width(l)).max().unwrap_or(0);
            let least = match self.kind {
                Kind::Info | Kind::Gauge => 1,
                Kind::Message | Kind::File => 9,
                _ => 21 + usize::from(self.full),
            };
            let mut need = (longest + 8).max(least);
            if self.is_list() {
                need = need.max(self.row_columns() + 6);
            }
            // Where the reference lets long buttons lie over each other, the box grows.
            let buttons = self.buttons.iter().map(|b| width(b) + 2);
            let gap = 1 + 2 * usize::from(self.full);
            need = need.max(match self.buttons.len() {
                0 => 0,
                1 => 3 + buttons.sum::<usize>(),
                many => 2 + (many + 1) * gap + buttons.sum::<usize>(),
            });
            if !self.title.is_empty() {
                need = need.max(width(&self.title) + 6);
            }
            wide = wide.max(need).min(columns);
            // A line that just fits counts as two.
            let count = self.wrapped(wide.saturating_sub(5)).len().max(1);
            let most = rows.saturating_sub(1).max(1);
            if count + extra > most && !self.is_list() {
                bar |= !matches!(self.kind, Kind::Input | Kind::Password);
                wide = (wide + 2).min(columns);
            }
            let room = most.saturating_sub(count + extra);
            list_rows = list_rows.min(room.max(1));
            height = height.max(count + extra + list_rows).min(most);
        } else if list_rows > height.saturating_sub(extra) {
            list_rows = height.saturating_sub(extra).max(1);
        }
        let (height, wide) = (height.min(rows), wide.min(columns));
        let same = self.place.area.filter(|area| {
            (area.rows, area.columns) == (height, wide)
                && area.bottom() <= rows
                && area.right() <= columns
        });
        let area = same.unwrap_or_else(|| match self.top_left {
            true => Area::new(0, 0, height, wide),
            false => Area::new((rows - height) / 2, (columns - wide) / 2, height, wide),
        });
        let lines = self.wrapped(wide.saturating_sub(4));
        let room = match self.kind {
            // The reference takes this from the height too where it needs it for no button.
            Kind::Info => height.saturating_sub(4),
            Kind::Gauge => height.saturating_sub(5),
            Kind::Message | Kind::YesNo | Kind::File => height.saturating_sub(extra),
            Kind::Input | Kind::Password => height.saturating_sub(extra - 1),
            Kind::Menu => height.saturating_sub(extra + list_rows),
            Kind::Checklist | Kind::Radiolist => height.saturating_sub(extra - 1 + list_rows),
        };
        let text_rows = room.min(lines.len());
        self.place = Place {
            area: Some(area),
            text_rows,
            list_rows: list_rows.min(height.saturating_sub(4)),
            bar: bar && !lines.is_empty(),
            lines,
        };
        self.scroll_to(self.top);
        self.reveal();
    }

    pub fn scroll_to(&mut self, top: usize) {
        let most = self.place.lines.len() - self.place.text_rows.min(self.place.lines.len());
        self.top = top.min(most);
    }
    pub fn list_most(&self) -> usize {
        self.rows.len().saturating_sub(self.place.list_rows)
    }
    /// Scroll the list as little as possible, so that the selected row is seen.
    pub fn reveal(&mut self) {
        let rows = self.place.list_rows.max(1);
        let least = (self.selected + 1).saturating_sub(rows);
        self.list_top = self.list_top.clamp(least, self.selected.max(least));
        self.list_top = self.list_top.min(self.list_most().max(least));
    }

    pub fn draw(&mut self, grid: &mut Grid, look: &Look) {
        let Some(area) = self.place.area else { return };
        if !self.backtitle.is_empty() {
            grid.put(0, 0, look.style(Part::RootText), &self.backtitle);
        }
        let before = grid.clone();
        let window = look.style(Part::Window);
        grid.fill(area, window);
        if look.shadows {
            let shadow = look.style(Part::Shadow);
            grid.fill(Area::new(area.top + 1, area.right(), area.rows, 1), shadow);
            grid.fill(
                Area::new(area.bottom(), area.left + 1, 1, area.columns),
                shadow,
            );
        }
        let border = look.style(Part::Border);
        grid.frame(area, border, border);
        self.draw_title(grid, area, look);
        let text_top = match self.kind {
            Kind::Info | Kind::Message | Kind::YesNo | Kind::File => 2,
            _ => 1,
        };
        self.draw_text(grid, area, area.top + text_top, look);
        // In a low box, this stays above the buttons.
        let under = if self.is_list() {
            self.place.list_rows
        } else {
            1
        };
        let least = (area.bottom()).saturating_sub(3 + under);
        let below = (area.top + self.place.text_rows + 2).min(least.max(area.top + 1));
        match self.kind {
            Kind::Input | Kind::Password => self.draw_field(grid, area, below, look),
            Kind::Gauge => self.draw_gauge(grid, area, look),
            _ if self.is_list() => self.draw_list(grid, area, below, look),
            _ => {}
        }
        self.draw_buttons(grid, area, look);
        // The parts of a box that is too small for them never reach over it.
        let shadow = usize::from(look.shadows);
        let own = Area {
            rows: area.rows + shadow,
            columns: area.columns + shadow,
            ..area
        };
        grid.restore_around(own, 0, &before);
    }

    fn draw_title(&self, grid: &mut Grid, area: Area, look: &Look) {
        let title = cut(&self.title, area.columns.saturating_sub(6));
        let room = width(title) + 4;
        if title.is_empty() || room > area.columns {
            return;
        }
        let border = look.style(Part::Border);
        let left = area.left + (area.columns - room) / 2;
        let at = grid.put(area.top, left, border, "\u{2524} ");
        let at = grid.put(area.top, at, look.style(Part::Title), title);
        grid.put(area.top, at, border, " \u{251c}");
    }

    fn draw_text(&self, grid: &mut Grid, area: Area, top: usize, look: &Look) {
        let style = look.style(Part::TextBox);
        let right = area.right() - 1;
        let place = &self.place;
        let columns = area.columns.saturating_sub(4);
        let shown = place.lines.iter().skip(self.top).take(place.text_rows);
        for (i, line) in shown.enumerate() {
            let row = Area::new(top + i, area.left + 2, 1, columns);
            grid.fill(row, style);
            grid.put_within(top + i, area.left + 2, right, style, line);
        }
        if !place.bar || place.text_rows == 0 {
            return;
        }
        let hidden = place.lines.len() - place.text_rows;
        let marks = bar(place.text_rows, self.top, hidden);
        for (i, mark) in marks.enumerate() {
            grid.put(top + i, right, style, mark);
        }
    }

    fn draw_field(&mut self, grid: &mut Grid, area: Area, row: usize, look: &Look) {
        let mark = (self.kind == Kind::Password).then_some("*");
        let room = area.columns.saturating_sub(4);
        if room == 0 {
            return;
        }
        self.first = first_seen(&self.field, self.first, room, mark);
        let style = look.style(Part::Entry);
        let (left, end) = (area.left + 2, area.left + 2 + room);
        grid.fill_with(Area::new(row, left, 1, room), style, "_");
        let text = self.field.shown(self.first, room, mark);
        grid.put_within(row, left, end, style, &text);
        if self.focus == Focus::Field {
            let before: usize = self.field.columns(mark).take(self.first).sum();
            grid.cursor = (row, left + self.field.cursor_column(mark) - before);
            grid.cursor_shown = true;
        }
    }

    fn draw_gauge(&self, grid: &mut Grid, area: Area, look: &Look) {
        let columns = area.columns.saturating_sub(6);
        let (row, left) = ((area.bottom()).saturating_sub(3), area.left + 3);
        if columns == 0 || row <= area.top {
            return;
        }
        let done = columns * self.percent / 100;
        grid.fill(
            Area::new(row, left, 1, columns),
            look.style(Part::EmptyScale),
        );
        grid.fill(Area::new(row, left, 1, done), look.style(Part::FullScale));
        let text = format!("{:3}%", self.percent);
        let start = left + columns.saturating_sub(4) / 2;
        for (i, c) in (start..left + columns).zip(text.chars()) {
            let part = match i < left + done {
                true => Part::FullScale,
                false => Part::EmptyScale,
            };
            if c != ' ' {
                grid.put(row, i, look.over(part), c.encode_utf8(&mut [0; 4]));
            }
        }
        grid.cursor = (row, start);
    }

    fn draw_list(&self, grid: &mut Grid, area: Area, top: usize, look: &Look) {
        let is_menu = self.kind == Kind::Menu;
        let shown = self.place.list_rows;
        let bar_columns = 2 * usize::from(self.rows.len() > shown);
        let (tags, items) = (self.tag_columns(), self.item_columns());
        let columns = self.row_columns();
        let left = match is_menu {
            true => area.columns.saturating_sub(tags + items + 1 + bar_columns) / 2,
            false => 3,
        };
        // A long row ends at the frame.
        let left = area.left + left.max(1);
        let mut end = (area.right() - 1).min(left + columns);
        // The bar has a column of its own.
        let bar_at = match is_menu {
            true => (left + columns + 2).min(area.right().saturating_sub(2)),
            false => (area.right().saturating_sub(5))
                .max(end + 1)
                .min(area.right().saturating_sub(2)),
        };
        if bar_columns > 0 {
            end = end.min(bar_at.saturating_sub(1));
        }
        let has_focus = self.focus == Focus::List;
        let plain = look.style(if is_menu {
            Part::ListBox
        } else {
            Part::CheckBox
        });
        let rows = self.rows.iter().enumerate();
        for (i, row) in rows.skip(self.list_top).take(shown) {
            let y = top + i - self.list_top;
            let is_selected = i == self.selected;
            let style = match (is_menu && is_selected, has_focus) {
                (true, true) => look.style(Part::ActSelListBox),
                (true, false) => look.style(Part::ActListBox),
                _ => plain,
            };
            let mut at = left;
            if !is_menu {
                let (open, mark, close) = match self.kind {
                    Kind::Radiolist => ("(", "*", ") "),
                    _ => ("[", "*", "] "),
                };
                let style = match is_selected && has_focus {
                    true => look.style(Part::ActCheckBox),
                    false => plain,
                };
                at = grid.put_within(y, at, end, plain, open);
                at = grid.put_within(y, at, end, style, if row.on { mark } else { " " });
                at = grid.put_within(y, at, end, plain, close);
            }
            if is_selected {
                grid.cursor = (y, at);
            }
            grid.fill(Area::new(y, at, 1, end.saturating_sub(at)), style);
            if !self.no_tags {
                grid.put_within(y, at, end, style, &row.tag_shown);
                at += tags + if is_menu { 1 } else { 2 };
            }
            if !self.no_items {
                grid.put_within(y, at, end, style, &row.text_shown);
            }
        }
        if bar_columns > 0 {
            let place = match is_menu {
                true => (self.selected, self.rows.len() - 1),
                false => (self.list_top, self.list_most()),
            };
            for (i, mark) in bar(shown, place.0, place.1).enumerate() {
                grid.put(top + i, bar_at, plain, mark);
            }
        }
    }

    /// The columns of the buttons in the box. They are the same for all texts, as long as those
    /// have the room.
    fn button_columns(&self, wide: usize) -> Vec<usize> {
        let widths: Vec<_> = self.buttons.iter().map(|b| width(b) + 2).collect();
        let (starts, room) = match widths[..] {
            [_] => (
                vec![(wide.saturating_sub(6) / 2).max(2)],
                wide.saturating_sub(1),
            ),
            _ => {
                let taken = if self.kind == Kind::YesNo { 12 } else { 14 };
                let gap = wide.saturating_sub(taken) / 3;
                (vec![gap, 7 + 2 * gap], wide)
            }
        };
        let ends: Vec<_> = starts.iter().zip(&widths).map(|(s, w)| s + w).collect();
        let fits = starts
            .iter()
            .skip(1)
            .zip(&ends)
            .all(|(next, end)| end < next)
            && ends.last().is_some_and(|&end| end <= room);
        if fits {
            return starts;
        }
        // Spread them over the box.
        let left = wide.saturating_sub(widths.iter().sum::<usize>());
        let gap = left / (widths.len() + 1);
        let mut at = 0;
        let place = |w: &usize| {
            let start = at + gap;
            at = start + w;
            start
        };
        widths.iter().map(place).collect()
    }

    fn draw_buttons(&self, grid: &mut Grid, area: Area, look: &Look) {
        let row = area.bottom().saturating_sub(3).max(area.top);
        let end = area.right();
        for (i, column) in self.button_columns(area.columns).into_iter().enumerate() {
            let text = &self.buttons[i];
            let is_focus = self.focus == Focus::Button(i);
            let column = area.left + column;
            let frame = look.style(Part::Button);
            if !self.full {
                let style = match is_focus {
                    true => frame,
                    false => look.style(Part::CompactButton),
                };
                grid.put_within(row, column, end, style, &format!("<{text}>"));
                if is_focus {
                    grid.cursor = (row, column + 1);
                }
                continue;
            }
            let down = usize::from(is_focus && self.pressed);
            let column = column.saturating_sub(1) + down;
            let place = Area::new(row.saturating_sub(2) + down, column, 3, width(text) + 4);
            if look.shadows && down == 0 {
                let shadow = look.style(Part::Shadow);
                grid.fill(Area::new(place.top + 1, place.right(), 3, 1), shadow);
                grid.fill(
                    Area::new(place.bottom(), place.left + 1, 1, place.columns),
                    shadow,
                );
            }
            let plain = match look.shadows {
                true => frame,
                false => Style::PLAIN,
            };
            let inside = if is_focus {
                look.style(Part::ActButton)
            } else {
                plain
            };
            grid.fill(place, plain);
            grid.frame(place, plain, plain);
            let blank = if look.shadows { inside } else { plain };
            grid.put(place.top + 1, column + 1, blank, " ");
            grid.put(place.top + 1, column + 2, inside, &format!("{text} "));
            if is_focus {
                grid.cursor = (place.top + 1, column + 2);
            }
        }
    }
}

/// The marks of a scroll bar, from its top.
fn bar(rows: usize, at: usize, most: usize) -> impl Iterator<Item = &'static str> {
    let thumb = match (rows, most) {
        (0..=3, _) | (_, 0) => 1,
        _ => 1 + at * (rows - 3) / most,
    };
    (0..rows).map(move |row| match row {
        0 if rows == 1 => THUMB,
        0 => UP,
        row if row + 1 == rows && rows > 2 => DOWN,
        row if row == thumb => THUMB,
        _ => TRACK,
    })
}

/// The first character of a field that is seen, so that the cursor has five characters beside it
/// where the text goes on.
fn first_seen(field: &Field, first: usize, room: usize, mark: Option<&str>) -> usize {
    let mut starts = vec![0];
    for wide in field.columns(mark) {
        starts.push(starts[starts.len() - 1] + wide);
    }
    let all = starts[starts.len() - 1];
    let at = starts[field.position()];
    let margin = 5.min(room / 2);
    let mut from = starts[first.min(starts.len() - 1)];
    from = from.max((at + margin + 1).saturating_sub(room));
    from = from.min(at.saturating_sub(margin));
    let after = usize::from(field.position() == field.len());
    from = from.min((all + after).saturating_sub(room));
    starts.iter().position(|&start| start >= from).unwrap_or(0)
}

/// `\n` stands for a line feed.
fn unescape(text: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(text.len());
    let mut rest = text;
    while let [first, after @ ..] = rest {
        rest = match (first, after) {
            (b'\\', [b'n', after @ ..]) => {
                plain.push(b'\n');
                after
            }
            _ => {
                plain.push(*first);
                after
            }
        };
    }
    plain
}

fn first_line(text: &[u8]) -> String {
    visible(text.split(|&b| b == b'\n').next().unwrap_or_default())
}
