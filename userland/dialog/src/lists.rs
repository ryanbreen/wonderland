//! menu, inputmenu, checklist, radiolist, and treeview.
use crate::{
    answer::Said,
    config::Part,
    options::{Code, Common, Flag, Kind, Wanted},
    text::Line,
    texts::{click_button, edit, first_seen},
    view::{End, Needs, Pane, Scroll, Set, View, Widget},
};
use bu_boxes::{
    text::{clusters, cut, visible, width},
    Area, Field, Grid, Key,
};

pub struct Row {
    pub tag: Vec<u8>,
    pub item: Vec<u8>,
    pub on: bool,
    pub depth: usize,
    pub help: Vec<u8>,
    /// How the item looks, with its columns aligned.
    shown: String,
    /// Its colors.
    look: Line,
}

pub struct List {
    pub pane: Pane,
    kind: Kind,
    list_height: i64,
    pub rows: Vec<Row>,
    pub at: usize,
    top: usize,
    /// The frame around the rows.
    frame: Area,
    /// Whether the list has the keys, and not the buttons.
    has_keys: bool,
    /// The new text of an item, while it is edited, and the first character of it that is seen.
    renamed: Option<(Field, usize)>,
    pub was_renamed: bool,
}

/// The rows of a list as the command line gives them.
pub fn rows(wanted: &Wanted) -> Result<Vec<Row>, String> {
    let common = &wanted.common;
    let is_menu = matches!(wanted.kind, Kind::Menu | Kind::InputMenu);
    let has_item = !common.is(Flag::NoItems)
        || common.is(Flag::NoTags)
        || matches!(wanted.kind, Kind::BuildList | Kind::TreeView);
    let mut rows = Vec::new();
    for group in wanted.groups() {
        let mut words = group.iter();
        let mut next = || words.next().cloned().unwrap_or_default();
        let tag = next();
        let item = if has_item { next() } else { Vec::new() };
        let on = !is_menu && matches!(&next().to_ascii_lowercase()[..], b"on" | b"1" | b"true");
        let depth = match wanted.kind {
            Kind::TreeView => crate::options::number(&next(), "'--treeview'")?,
            _ => 0,
        };
        let help = if common.is(Flag::ItemHelp) {
            next()
        } else {
            Vec::new()
        };
        let look = Line::one(&item, common);
        rows.push(Row {
            shown: look.text().to_owned(),
            look,
            tag,
            item,
            on,
            depth: usize::try_from(depth).unwrap_or(0).min(100),
            help,
        });
    }
    if !common.column_separator.is_empty() {
        align(&mut rows, common);
    }
    if matches!(wanted.kind, Kind::Radiolist | Kind::TreeView) {
        // One row at most is on.
        let first = rows.iter().position(|r| r.on);
        for (i, row) in rows.iter_mut().enumerate() {
            row.on = Some(i) == first;
        }
    }
    Ok(rows)
}

/// Put what stands between separators into columns.
fn align(rows: &mut [Row], common: &Common) {
    let split = |row: &Row| Line::split(&row.item, &common.column_separator, common);
    let parts: Vec<Vec<Line>> = rows.iter().map(split).collect();
    let count = parts.iter().map(Vec::len).max().unwrap_or(0);
    let wide = |i: usize| parts.iter().filter_map(|p| p.get(i)).map(Line::width).max();
    let widths: Vec<_> = (0..count).map(|i| wide(i).unwrap_or(0)).collect();
    for (row, parts) in rows.iter_mut().zip(&parts) {
        row.look = Line::default();
        for (part, &wide) in parts.iter().zip(&widths) {
            row.look.append(part, wide + 1);
        }
        row.look.trim_end();
        row.look.text().clone_into(&mut row.shown);
    }
}

/// Write a text whose first character can be the letter that chooses it.
pub fn put_with_letter(
    view: &View,
    grid: &mut Grid,
    place: (usize, usize, usize),
    text: &str,
    is_selected: bool,
) -> usize {
    let (row, left, end) = place;
    let (key, rest) = match (is_selected, view.is(Flag::NoHotList)) {
        (true, false) => (Part::TagKeySelected, Part::TagSelected),
        (false, false) => (Part::TagKey, Part::Tag),
        (true, true) => (Part::ItemSelected, Part::ItemSelected),
        (false, true) => (Part::Item, Part::Item),
    };
    let first = clusters(text).next().map_or(0, str::len);
    let at = grid.put_within(row, left, end, view.style(key), &text[..first]);
    grid.put_within(row, at, end, view.style(rest), &text[first..])
}

/// The help of an item, in the last row of the screen.
pub fn draw_item_help(view: &View, grid: &mut Grid, help: &[u8]) {
    if !view.is(Flag::ItemHelp) || grid.rows == 0 {
        return;
    }
    let row = grid.rows - 1;
    let style = view.style(Part::ItemHelp);
    grid.fill(Area::new(row, 0, 1, grid.columns), style);
    grid.put(row, 1, style, &visible(help));
}

impl List {
    pub fn new(wanted: &Wanted, sizes: [i64; 3]) -> Result<Self, String> {
        let common = &wanted.common;
        let set = match wanted.kind {
            Kind::InputMenu => Set::OkRenameCancel,
            _ => Set::OkCancel,
        };
        let rows = rows(wanted)?;
        let default = &common.default_item;
        let at = rows
            .iter()
            .position(|r| !default.is_empty() && r.tag == *default);
        let mut pane = Pane::new(common, wanted.text(0), sizes[0], sizes[1], set);
        Ok(Self {
            has_keys: pane.buttons.visits_list(common),
            pane,
            kind: wanted.kind,
            list_height: sizes[2],
            rows,
            at: at.unwrap_or(0),
            top: 0,
            frame: Area::new(0, 0, 0, 0),
            renamed: None,
            was_renamed: false,
        })
    }

    pub fn said(&self) -> Said {
        let row = self.rows.get(self.at);
        let words = match self.has_checks() {
            true => self.rows.iter().filter(|r| r.on).collect(),
            false => Vec::from_iter(row),
        };
        Said {
            item: row.map(|row| (row.tag.clone(), row.help.clone())),
            renamed: row.filter(|_| self.was_renamed).map(|row| row.item.clone()),
            words: words.into_iter().map(|row| row.tag.clone()).collect(),
            is_secret: false,
        }
    }

    fn has_checks(&self) -> bool {
        !matches!(self.kind, Kind::Menu | Kind::InputMenu)
    }

    /// The columns of the tags, of the items, and of all that a row has.
    fn columns(&self, view: &View) -> (usize, usize, usize) {
        let all = |text: &dyn Fn(&Row) -> usize| self.rows.iter().map(text).max().unwrap_or(0);
        let hides_tags = view.is(Flag::NoTags) || self.kind == Kind::TreeView;
        let tags = if hides_tags {
            0
        } else {
            all(&|r| width(&visible(&r.tag)))
        };
        let items = all(&|r| width(&r.shown) + 3 * r.depth);
        if self.kind == Kind::TreeView {
            // As if the longest item were the deepest one.
            let deepest = all(&|r| width(&r.shown)) + 3 * all(&|r| r.depth);
            return (0, items, 4 + deepest);
        }
        let checks = if self.has_checks() { 4 } else { 0 };
        (tags, items, checks + tags + 2 + items)
    }

    fn visible_rows(&self) -> usize {
        let rows = self.frame.rows.saturating_sub(2);
        if self.kind == Kind::InputMenu {
            rows / 3
        } else {
            rows
        }
    }

    fn reveal(&mut self) {
        let seen = self.visible_rows().max(1);
        self.top = self
            .top
            .min(self.at)
            .max((self.at + 1).saturating_sub(seen));
    }

    /// The letter of a row, and the next row that has it.
    fn of_letter(&self, view: &View, letter: u8) -> Option<usize> {
        let count = self.rows.len();
        let has = |i: &usize| {
            let row = &self.rows[*i];
            let text = match view.is(Flag::NoTags) || self.kind == Kind::TreeView {
                true => row.shown.as_bytes(),
                false => &row.tag,
            };
            text.first()
                .is_some_and(|b| b.eq_ignore_ascii_case(&letter))
        };
        (self.at + 1..count).chain(0..self.at).find(has)
    }

    fn draw_rows(&mut self, view: &View, grid: &mut Grid) {
        let inside = self.frame.inside();
        let (tags, _, all) = self.columns(view);
        let left = inside.left + inside.columns.saturating_sub(all) / 2;
        let end = inside.right();
        let seen = self.visible_rows();
        let gap = if tags > 0 { 2 } else { 0 };
        for (i, row) in self.rows.iter().enumerate().skip(self.top).take(seen) {
            let y = inside.top + i - self.top;
            let is_selected = i == self.at;
            let part = |yes, no| view.style(if is_selected { yes } else { no });
            let mut at = left;
            if self.has_checks() {
                let marks = match (self.kind == Kind::Checklist, row.on) {
                    (true, true) => "[*]",
                    (true, false) => "[ ]",
                    (false, true) => "(*)",
                    (false, false) => "( )",
                };
                let style = part(Part::CheckSelected, Part::Check);
                grid.put_within(y, at, end, style, marks);
                at += 4;
            }
            for _ in 0..row.depth {
                let style = part(Part::ItemSelected, Part::Item);
                grid.put_within(y, at, end, style, "\u{2502}  ");
                at += 3;
            }
            if tags == 0 {
                put_with_letter(view, grid, (y, at, end), &row.shown, is_selected);
                row.look.tint(grid, y, at, end);
                if is_selected && self.has_keys {
                    cursor(grid, y, left, self.has_checks());
                }
                continue;
            }
            // The tags give way to the items in a narrow box.
            put_with_letter(view, grid, (y, at, end), &visible(&row.tag), is_selected);
            at += tags + gap;
            grid.put_within(y, at, end, part(Part::ItemSelected, Part::Item), &row.shown);
            row.look.tint(grid, y, at, end);
            if is_selected && self.has_keys {
                cursor(grid, y, left, self.has_checks());
            }
        }
    }

    /// The rows of an inputmenu: each item in a frame of its own.
    fn draw_fields(&mut self, view: &View, grid: &mut Grid) {
        let inside = self.frame.inside();
        let (tags, ..) = self.columns(view);
        let left = (inside.left + tags + 2).min(inside.right());
        let room = inside.right().saturating_sub(left + 1);
        for i in self.top..self.rows.len().min(self.top + self.visible_rows()) {
            let is_selected = i == self.at;
            let is_edited = is_selected && self.renamed.is_some();
            let y = inside.top + 3 * (i - self.top);
            let tag = visible(&self.rows[i].tag);
            let part = match is_selected && !is_edited {
                true => Part::ItemSelected,
                false => Part::Item,
            };
            let area = Area::new(y, left, 3, room);
            let whole = if is_selected {
                Part::ItemSelected
            } else {
                Part::Item
            };
            grid.fill(
                Area::new(y, inside.left, 3, inside.columns),
                view.style(whole),
            );
            put_with_letter(view, grid, (y + 1, inside.left, left), &tag, is_selected);
            grid.fill(area, view.style(part));
            view.frame(grid, area, part, part);
            let place = area.inside();
            let Some((field, first)) = self.renamed.as_mut().filter(|_| is_edited) else {
                let text = cut(&self.rows[i].shown, place.columns);
                grid.put_within(y + 1, place.left, place.right(), view.style(part), text);
                continue;
            };
            *first = first_seen(field, *first, place.columns, None);
            let before: usize = field.columns(None).take(*first).sum();
            let text = field.shown(*first, place.columns, None);
            grid.put_within(y + 1, place.left, place.right(), view.style(part), &text);
            grid.cursor = (y + 1, place.left + field.cursor_column(None) - before);
            grid.cursor_shown = true;
        }
    }

    fn move_to(&mut self, at: usize) {
        self.at = at.min(self.rows.len().saturating_sub(1));
        self.reveal();
    }

    /// Mark the row, or take its mark away.
    fn mark(&mut self) {
        let Some(on) = self.rows.get(self.at).map(|r| r.on) else {
            return;
        };
        if self.kind == Kind::Checklist {
            self.rows[self.at].on = !on;
            return;
        }
        for (i, row) in self.rows.iter_mut().enumerate() {
            row.on = i == self.at;
        }
    }

    /// Rename does not end the box yet.
    fn finish(&mut self, end: End) -> Option<End> {
        if self.kind == Kind::InputMenu && end == End::Button(Code::Extra) {
            let item = &self.rows.get(self.at)?.item;
            let mut field = Field::new(item);
            field.home();
            self.renamed = Some((field, 0));
            return None;
        }
        Some(end)
    }

    /// Keys that choose a row. False for the others.
    fn choose(&mut self, view: &View, key: &Key) -> bool {
        let seen = self.visible_rows().max(1);
        let last = self.rows.len().saturating_sub(1);
        match key {
            Key::Up | Key::Byte(b'-' | 16) => self.move_to(self.at.saturating_sub(1)),
            Key::Down | Key::Byte(b'+' | 14) => self.move_to(self.at + 1),
            Key::PageUp => {
                // First to the top of what is seen, and then a page before it.
                self.move_to(match self.at == self.top {
                    true => self.at.saturating_sub(seen),
                    false => self.top,
                });
            }
            Key::PageDown => {
                self.move_to(self.at + seen);
            }
            Key::Home => self.move_to(0),
            Key::End => self.move_to(last),
            Key::Byte(digit @ b'1'..=b'9') => {
                let row = self.top + usize::from(digit - b'1');
                if row > last || usize::from(digit - b'1') >= seen {
                    return false;
                }
                self.move_to(row);
            }
            Key::Byte(letter) if letter.is_ascii_graphic() && !view.is(Flag::NoHotList) => {
                match self.of_letter(view, *letter) {
                    Some(row) => self.move_to(row),
                    None => return false,
                }
            }
            _ => return false,
        }
        true
    }
}

fn cursor(grid: &mut Grid, row: usize, left: usize, has_checks: bool) {
    grid.cursor = (row, left + usize::from(has_checks));
    grid.cursor_shown = true;
}

impl Widget for List {
    fn name(&self) -> &'static str {
        match self.kind {
            Kind::Checklist => "checklist",
            Kind::Radiolist => "radiolist",
            Kind::TreeView => "treeview",
            _ => "menu",
        }
    }

    fn arrange(&mut self, view: &View) {
        let count = self.rows.len();
        let (_, auto_width) = self.pane.is_auto();
        let list = match usize::try_from(self.list_height) {
            Ok(0) => count,
            Ok(rows) => rows,
            Err(_) => view.stage.rows,
        };
        // A list without a height makes the box higher than the command line says.
        self.pane.added = if self.list_height == 0 { count } else { 0 };
        let (tags, items, _) = self.columns(view);
        let is_tree = self.kind == Kind::TreeView;
        let columns = match is_tree {
            true => {
                let most = |of: &dyn Fn(&Row) -> usize| self.rows.iter().map(of).max().unwrap_or(0);
                let tags = most(&|r| width(&visible(&r.tag)));
                (items + 8).max(tags + most(&|r| width(&r.shown)) + 14)
            }
            false => tags + items + 14,
        };
        self.pane.buttons.shows_letters = false;
        self.pane.arrange(
            view,
            Needs {
                rows: list.max(1) + 7 + usize::from(auto_width),
                columns: columns.max(30),
                kept: 7,
                snug: false,
            },
        );
        let area = self.pane.area;
        let top = area.top + 1 + self.pane.text_rows;
        let bottom = area.bottom().saturating_sub(3);
        let margin = if is_tree { 1 } else { 2 };
        self.frame = Area::new(
            top,
            area.left + margin,
            bottom.saturating_sub(top),
            area.columns.saturating_sub(2 * margin),
        );
        self.top = self.top.min(count.saturating_sub(self.visible_rows()));
        self.reveal();
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let frame = self.frame;
        grid.fill(frame, view.style(Part::MenuBox));
        view.frame(grid, frame, Part::MenuBoxBorder2, Part::MenuBoxBorder);
        let (_, _, all) = self.columns(view);
        match self.kind {
            Kind::InputMenu => self.draw_fields(view, grid),
            _ => self.draw_rows(view, grid),
        }
        let scroll = Scroll {
            top: self.top,
            seen: self.visible_rows(),
            all: self.rows.len(),
        };
        let arrows = match self.has_checks() {
            true => frame.columns.saturating_sub(2 + all) / 2 + 5,
            false => 5,
        };
        scroll.draw(view, grid, frame, arrows);
        scroll.draw_bar(view, grid, frame.inside());
        let is_edited = self.renamed.is_some();
        self.pane
            .draw_buttons(view, grid, true, !self.has_keys && !is_edited);
        if let Some(row) = self.rows.get(self.at) {
            draw_item_help(view, grid, &row.help);
        }
    }

    fn takes_escape(&self) -> bool {
        self.renamed.is_some()
    }

    fn press(&mut self, view: &View, key: &Key) -> Option<End> {
        if let Some((field, _)) = &mut self.renamed {
            match key {
                Key::Escape => self.renamed = None,
                Key::Enter => {
                    let row = self.rows.get_mut(self.at)?;
                    row.item = field.bytes();
                    self.was_renamed = true;
                    return Some(End::Button(Code::Extra));
                }
                key => {
                    edit(field, key, view.common.max_input);
                }
            }
            return None;
        }
        // On the buttons, letters choose them, if Tab has a way to the list.
        let on_buttons = view.is(Flag::VisitItems) && !self.has_keys;
        if on_buttons {
            if let Some(button) = self.pane.buttons.of_letter(key) {
                let end = self.pane.buttons.choose(button);
                return self.finish(end);
            }
        }
        if self.choose(view, key) {
            return None;
        }
        let is_back = matches!(key, Key::Modified(tab, 1) if **tab == Key::Byte(b'\t'));
        match key {
            Key::Byte(b'\t') | Key::Modified(..) if view.is(Flag::VisitItems) => {
                let (at, last) = (
                    self.pane.buttons.at,
                    self.pane.buttons.len().saturating_sub(1),
                );
                let edge = if is_back { 0 } else { last };
                match self.has_keys {
                    true => {
                        self.has_keys = false;
                        self.pane.buttons.at = last - edge;
                    }
                    false if at == edge => {
                        self.has_keys = true;
                        self.pane.buttons.at = 0;
                    }
                    false => self.pane.buttons.step(!is_back),
                }
            }
            Key::Byte(b'\t') | Key::Right => self.pane.buttons.step(true),
            Key::Modified(..) if is_back => self.pane.buttons.step(false),
            Key::Left => self.pane.buttons.step(false),
            Key::Byte(b' ') if self.has_checks() => self.mark(),
            key => {
                let end = self.pane.buttons.pressed(key)?;
                return self.finish(end);
            }
        }
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        if self.renamed.is_some() {
            return None;
        }
        let inside = self.frame.inside();
        if inside.contains(row, column) {
            let high = if self.kind == Kind::InputMenu { 3 } else { 1 };
            let chosen = self.top + (row - inside.top) / high;
            if chosen < self.rows.len() {
                self.at = chosen;
                if self.has_checks() {
                    self.mark();
                }
            }
            return None;
        }
        let end = click_button(&mut self.pane, row, column)?;
        self.finish(end)
    }
}

/// buildlist: two lists, and items that move from one to the other.
pub struct Build {
    pane: Pane,
    list_height: i64,
    pub rows: Vec<Row>,
    /// The rows of the two lists, by their number.
    sides: [Vec<usize>; 2],
    at: [usize; 2],
    top: [usize; 2],
    side: usize,
    frames: [Area; 2],
    has_keys: bool,
}

impl Build {
    pub fn new(wanted: &Wanted, sizes: [i64; 3]) -> Result<Self, String> {
        let common = &wanted.common;
        let rows = rows(wanted)?;
        let of = |on: bool| (0..rows.len()).filter(|&i| rows[i].on == on).collect();
        let sides: [Vec<usize>; 2] = [of(false), of(true)];
        let default = &common.default_item;
        let find = |side: &Vec<usize>| side.iter().position(|&i| rows[i].tag == *default);
        let at = [&sides[0], &sides[1]].map(find);
        let mut pane = Pane::new(common, wanted.text(0), sizes[0], sizes[1], Set::OkCancel);
        Ok(Self {
            has_keys: pane.buttons.visits_list(common),
            pane,
            list_height: sizes[2],
            side: usize::from(at[0].is_none() && (at[1].is_some() || sides[0].is_empty())),
            at: at.map(|at| at.unwrap_or(0)),
            rows,
            sides,
            top: [0; 2],
            frames: [Area::new(0, 0, 0, 0); 2],
        })
    }

    /// The columns of the longest item.
    fn widest(&self) -> usize {
        self.rows.iter().map(|r| width(&r.shown)).max().unwrap_or(0)
    }

    /// What is chosen, in the order of the right list.
    pub fn said(&self) -> Said {
        let chosen = self.sides[1].iter().map(|&i| &self.rows[i]);
        Said {
            item: self
                .current()
                .map(|row| (row.tag.clone(), row.help.clone())),
            words: chosen.map(|row| row.tag.clone()).collect(),
            ..Said::default()
        }
    }

    fn current(&self) -> Option<&Row> {
        let row = self.sides[self.side].get(self.at[self.side])?;
        self.rows.get(*row)
    }

    fn seen(&self) -> usize {
        self.frames[0].rows.saturating_sub(2).max(1)
    }

    fn move_to(&mut self, at: usize) {
        let (side, seen) = (self.side, self.seen());
        let at = at.min(self.sides[side].len().saturating_sub(1));
        self.at[side] = at;
        self.top[side] = self.top[side].min(at).max((at + 1).saturating_sub(seen));
    }

    /// Bring the item to the other list.
    fn give(&mut self, view: &View) {
        let (side, at) = (self.side, self.at[self.side]);
        if at >= self.sides[side].len() {
            return;
        }
        let row = self.sides[side].remove(at);
        let other = 1 - side;
        self.sides[other].push(row);
        if !(view.is(Flag::Reorder) && other == 1) {
            self.sides[other].sort_unstable();
        }
        self.rows[row].on = other == 1;
        self.move_to(at);
        if self.sides[side].is_empty() {
            self.side = other;
            self.move_to(self.at[other]);
        }
    }
}

impl Widget for Build {
    fn name(&self) -> &'static str {
        "buildlist"
    }

    fn arrange(&mut self, view: &View) {
        let list = match usize::try_from(self.list_height) {
            Ok(0) => self.rows.len(),
            Ok(rows) => rows,
            Err(_) => view.stage.rows,
        };
        self.pane.added = if self.list_height == 0 { list } else { 0 };
        let (_, auto_width) = self.pane.is_auto();
        // The width has room for the tags too, which are not shown.
        let tags = self
            .rows
            .iter()
            .map(|r| width(&visible(&r.tag)))
            .max()
            .unwrap_or(0);
        let columns = 2 * (tags + self.widest()) + 17;
        self.pane.arrange(
            view,
            Needs {
                rows: list.max(1) + 7 + usize::from(auto_width),
                columns: columns.max(30),
                kept: 7,
                snug: false,
            },
        );
        let area = self.pane.area;
        let top = area.top + 1 + self.pane.text_rows;
        let rows = area.bottom().saturating_sub(3).saturating_sub(top);
        let columns = area.columns.saturating_sub(4) / 2;
        self.frames = [
            Area::new(top, area.left + 2, rows, columns),
            Area::new(top, area.left + 3 + columns, rows, columns),
        ];
        for side in [1 - self.side, self.side] {
            let now = std::mem::replace(&mut self.side, side);
            self.move_to(self.at[side]);
            self.side = now;
        }
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let columns = self.widest() + 6;
        for side in 0..2 {
            let frame = self.frames[side];
            let inside = frame.inside();
            grid.fill(frame, view.style(Part::MenuBox));
            view.frame(grid, frame, Part::MenuBoxBorder2, Part::MenuBoxBorder);
            let indent = inside.columns.saturating_sub(columns) / 2;
            let left = inside.left + indent;
            let seen = inside.rows;
            let last = self.sides[side]
                .len()
                .saturating_sub(self.top[side])
                .min(seen);
            let blank = Area::new(inside.top + last, inside.left, seen - last, inside.columns);
            grid.fill(blank, view.style(Part::Dialog));
            for (i, &row) in self.sides[side]
                .iter()
                .enumerate()
                .skip(self.top[side])
                .take(seen)
            {
                let is_selected = side == self.side && i == self.at[side];
                let y = inside.top + i - self.top[side];
                let place = (y, left, inside.right());
                put_with_letter(view, grid, place, &self.rows[row].shown, is_selected);
                self.rows[row].look.tint(grid, y, left, inside.right());
                if is_selected && self.has_keys {
                    cursor(grid, y, left, false);
                }
            }
            let scroll = Scroll {
                top: self.top[side],
                seen,
                all: self.sides[side].len(),
            };
            scroll.draw(view, grid, frame, indent + 5);
            scroll.draw_bar(view, grid, inside);
        }
        self.pane.buttons.shows_letters = false;
        self.pane.draw_buttons(view, grid, true, !self.has_keys);
        if let Some(row) = self.current() {
            draw_item_help(view, grid, &row.help);
        }
    }

    fn press(&mut self, view: &View, key: &Key) -> Option<End> {
        let (side, at) = (self.side, self.at[self.side]);
        let visits = view.is(Flag::VisitItems);
        if visits && !self.has_keys {
            if let Some(button) = self.pane.buttons.of_letter(key) {
                return Some(self.pane.buttons.choose(button));
            }
        }
        let is_back = matches!(key, Key::Modified(tab, 1) if **tab == Key::Byte(b'\t'));
        match key {
            Key::Up | Key::Byte(b'-' | 16) => self.move_to(at.saturating_sub(1)),
            Key::Down | Key::Byte(b'+' | 14) => self.move_to(at + 1),
            Key::PageUp => self.move_to(at.saturating_sub(self.seen())),
            Key::PageDown => self.move_to(at + self.seen()),
            Key::Home => self.move_to(0),
            Key::End => self.move_to(usize::MAX),
            Key::Byte(b'^') => self.side = 0,
            Key::Byte(b'$') => self.side = 1,
            Key::Byte(b' ') => self.give(view),
            // Tab goes over the left list, the right one, and the buttons.
            Key::Byte(b'\t') | Key::Modified(..) if visits => {
                let (button, last) = (self.pane.buttons.at, self.pane.buttons.len() - 1);
                let now = if self.has_keys { side } else { 2 + button };
                let count = last + 3;
                let next = (now + if is_back { count - 1 } else { 1 }) % count;
                self.has_keys = next < 2;
                match next {
                    0 | 1 => (self.side, self.pane.buttons.at) = (next, 0),
                    _ => self.pane.buttons.at = next - 2,
                }
            }
            Key::Byte(b'\t') | Key::Right => self.pane.buttons.step(true),
            Key::Left => self.pane.buttons.step(false),
            Key::Modified(..) if is_back => self.pane.buttons.step(false),
            Key::Enter | Key::Byte(4) => return self.pane.buttons.pressed(key),
            Key::Byte(letter) if letter.is_ascii_graphic() && !view.is(Flag::NoHotList) => {
                let has = |i: &usize| {
                    let text = self.rows[self.sides[side][*i]].shown.as_bytes();
                    text.first().is_some_and(|b| b.eq_ignore_ascii_case(letter))
                };
                let count = self.sides[side].len();
                if let Some(row) = (at + 1..count).chain(0..at.min(count)).find(has) {
                    self.move_to(row);
                }
            }
            _ => {}
        }
        None
    }

    fn click(&mut self, view: &View, row: usize, column: usize) -> Option<End> {
        for side in 0..2 {
            let inside = self.frames[side].inside();
            let chosen = self.top[side] + row.saturating_sub(inside.top);
            if inside.contains(row, column) && chosen < self.sides[side].len() {
                self.side = side;
                self.at[side] = chosen;
                self.give(view);
                return None;
            }
        }
        click_button(&mut self.pane, row, column)
    }
}
