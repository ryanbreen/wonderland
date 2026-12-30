//! fselect and dselect: a line for a path, and what is in its directory.
use crate::{
    config::Part,
    inputs::is_back,
    options::{Kind, Wanted},
    texts::{click_button, edit, first_seen, press_button},
    view::{End, Needs, Pane, Scroll, Set, View, Widget},
};
use bu_boxes::{text::visible, Area, Field, Grid, Key};
use std::{
    ffi::OsStr,
    os::unix::ffi::{OsStrExt, OsStringExt},
};

#[derive(Default)]
struct Names {
    all: Vec<Vec<u8>>,
    /// The one that is chosen, if there is one.
    at: usize,
    top: usize,
}

impl Names {
    fn move_to(&mut self, at: usize, seen: usize) {
        self.at = at.min(self.all.len().saturating_sub(1));
        self.top = self
            .top
            .min(self.at)
            .max((self.at + 1).saturating_sub(seen.max(1)));
    }

    /// Go to the first name that is not before this one.
    fn find(&mut self, start: &[u8], seen: usize) {
        let has = |name: &Vec<u8>| name.starts_with(start);
        let at = self.all.iter().position(has);
        let next = at.or_else(|| self.all.iter().position(|name| &name[..] >= start));
        self.move_to(next.unwrap_or(usize::MAX), seen);
    }
}

/// What has the keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    Path,
    Buttons,
    List(usize),
}

pub struct Files {
    pane: Pane,
    pub path: Field,
    first: usize,
    /// The directories, and the files unless only directories are wanted.
    lists: Vec<Names>,
    /// The directory that was read.
    directory: Option<Vec<u8>>,
    focus: Focus,
}

/// The part of a path up to its last slash, and what follows.
fn split(path: &[u8]) -> (&[u8], &[u8]) {
    let slash = path.iter().rposition(|&b| b == b'/');
    path.split_at(slash.map_or(0, |at| at + 1))
}

impl Files {
    pub fn new(wanted: &Wanted, height: i64, width: i64) -> Self {
        let height = if height > 0 { height + 10 } else { height };
        let count = if wanted.kind == Kind::SelectFile {
            2
        } else {
            1
        };
        let pane = Pane::new(&wanted.common, b"", height, width, Set::OkCancel);
        let mut files = Self {
            focus: match pane.buttons.visits_field(&wanted.common) {
                true => Focus::Path,
                false => Focus::Buttons,
            },
            pane,
            path: Field::new(wanted.text(0)),
            first: 0,
            lists: (0..count).map(|_| Names::default()).collect(),
            directory: None,
        };
        files.follow();
        files
    }

    fn seen(&self) -> usize {
        self.pane.area.rows.saturating_sub(10)
    }

    /// Show what fits the path.
    fn follow(&mut self) {
        let path = self.path.bytes();
        let (directory, name) = split(&path);
        if self.directory.as_deref() != Some(directory) {
            self.directory = Some(directory.to_vec());
            self.read(directory);
        }
        let seen = self.seen();
        for list in &mut self.lists {
            list.find(name, seen);
        }
    }

    fn read(&mut self, directory: &[u8]) {
        let from = if directory.is_empty() {
            b"."
        } else {
            directory
        };
        let entries = std::fs::read_dir(OsStr::from_bytes(from));
        let mut names = [vec![b".".to_vec(), b"..".to_vec()], Vec::new()];
        for entry in entries.into_iter().flatten().flatten() {
            let is_directory = std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir());
            names[usize::from(!is_directory)].push(entry.file_name().into_vec());
        }
        for (list, mut names) in self.lists.iter_mut().zip(names) {
            names.sort_unstable();
            *list = Names {
                all: names,
                ..Names::default()
            };
        }
    }

    /// Put the name that is chosen into the path.
    fn copy(&mut self, list: usize) {
        let names = &self.lists[list];
        let Some(name) = names.all.get(names.at) else {
            return;
        };
        let path = self.path.bytes();
        let new = [split(&path).0, name].concat();
        self.path = Field::new(&new);
        self.focus = Focus::Path;
        self.follow();
    }

    /// Make the name longer, as far as all names that start with it agree. Without one, the
    /// blank itself is typed.
    fn complete(&mut self) -> bool {
        let path = self.path.bytes();
        let (directory, name) = split(&path);
        let mut found = Vec::new();
        for (i, list) in self.lists.iter().enumerate() {
            let fits = list.all.iter().filter(|n| n.starts_with(name));
            found.extend(fits.map(|n| (i == 0, n)));
        }
        let Some((_, first)) = found.first() else {
            return false;
        };
        let agree = |n: &[u8]| first.iter().zip(n).take_while(|(a, b)| a == b).count();
        let long = found.iter().map(|(_, n)| agree(n)).min().unwrap_or(0);
        let mut new = [directory, &first[..long]].concat();
        if let [(true, _)] = found[..] {
            new.push(b'/');
        }
        if new != path {
            self.path = Field::new(&new);
            self.follow();
        }
        true
    }

    fn step(&mut self, back: bool) {
        let mut order = vec![Focus::Path];
        order.extend((0..self.pane.buttons.len()).map(|_| Focus::Buttons));
        order.extend((0..self.lists.len()).map(Focus::List));
        let first = match self.focus {
            Focus::Buttons => 1 + self.pane.buttons.at,
            focus => order.iter().position(|f| *f == focus).unwrap_or(0),
        };
        let next = (first + if back { order.len() - 1 } else { 1 }) % order.len();
        self.focus = order[next];
        self.pane.buttons.at = if self.focus == Focus::Buttons {
            next - 1
        } else {
            0
        };
    }

    /// The frames of the lists, and that of the path.
    fn frames(&self) -> (Vec<Area>, Area) {
        let area = self.pane.area;
        let columns = area.columns.saturating_sub(4);
        let each = columns / self.lists.len();
        let path = Area::new(
            area.bottom().saturating_sub(6).max(area.top),
            area.left + 2,
            3,
            columns,
        );
        let rows = path.top.saturating_sub(area.top + 2);
        let lists = (0..self.lists.len())
            .map(|i| Area::new(area.top + 2, area.left + 2 + i * each, rows, each))
            .collect();
        (lists, path)
    }
}

impl Widget for Files {
    fn name(&self) -> &'static str {
        if self.focus == Focus::Path {
            "fselect2"
        } else {
            "fselect"
        }
    }

    fn arrange(&mut self, view: &View) {
        self.pane.arrange(
            view,
            Needs {
                rows: 17,
                columns: 34,
                kept: 10,
                snug: true,
            },
        );
        let seen = self.seen();
        for list in &mut self.lists {
            list.top = 0;
            list.move_to(list.at, seen);
        }
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let (frames, path) = self.frames();
        let plain = view.style(Part::Dialog);
        let last = self.pane.area.right().saturating_sub(1);
        for (i, (list, frame)) in self.lists.iter().zip(&frames).enumerate() {
            let label = if i == 0 { "Directories" } else { "Files" };
            grid.put_within(frame.top - 1, frame.left, last, plain, label);
            view.frame(grid, *frame, Part::MenuBoxBorder2, Part::MenuBoxBorder);
            let inside = frame.inside();
            grid.fill(inside, view.style(Part::Item));
            for (row, name) in list.all.iter().skip(list.top).take(inside.rows).enumerate() {
                let is_chosen = list.top + row == list.at;
                let part = if is_chosen {
                    Part::ItemSelected
                } else {
                    Part::Item
                };
                let y = inside.top + row;
                let name = visible(name);
                grid.put_within(y, inside.left, inside.right(), view.style(part), &name);
                if is_chosen && self.focus == Focus::List(i) {
                    grid.cursor = (y, inside.left);
                    grid.cursor_shown = true;
                }
            }
            let scroll = Scroll {
                top: list.top,
                seen: inside.rows,
                all: list.all.len(),
            };
            scroll.draw(view, grid, *frame, 7);
            scroll.draw_bar(view, grid, inside);
        }
        let has_buttons = self.focus == Focus::Buttons;
        self.pane.draw_buttons(view, grid, true, has_buttons);
        view.frame(grid, path, Part::MenuBoxBorder2, Part::MenuBoxBorder);
        let inside = path.inside();
        self.first = first_seen(&self.path, self.first, inside.columns, None);
        let text = self.path.shown(self.first, inside.columns, None);
        let style = view.style(Part::InputBox);
        grid.fill(inside, style);
        grid.put_within(inside.top, inside.left, inside.right(), style, &text);
        if self.focus == Focus::Path {
            let before: usize = self.path.columns(None).take(self.first).sum();
            grid.cursor = (
                inside.top,
                inside.left + self.path.cursor_column(None) - before,
            );
            grid.cursor_shown = true;
        }
    }

    fn press(&mut self, view: &View, key: &Key) -> Option<End> {
        match key {
            Key::Byte(b'\t') => self.step(false),
            key if is_back(key) => self.step(true),
            Key::Enter => return self.pane.buttons.pressed(key),
            key => match self.focus {
                Focus::Path => match key {
                    Key::Down => self.step(false),
                    Key::Up => self.step(true),
                    Key::Byte(b' ') if self.complete() => {}
                    key => {
                        if edit(&mut self.path, key, view.common.max_input) {
                            self.follow();
                        }
                    }
                },
                Focus::Buttons => match key {
                    Key::Byte(b' ') => {
                        self.complete();
                    }
                    Key::Down | Key::Right => self.step(false),
                    Key::Up | Key::Left => self.step(true),
                    key => return press_button(&mut self.pane, key),
                },
                Focus::List(i) => {
                    let seen = self.seen().max(1);
                    let list = &mut self.lists[i];
                    match key {
                        Key::Up => list.move_to(list.at.saturating_sub(1), seen),
                        Key::Down => list.move_to(list.at + 1, seen),
                        Key::PageUp => list.move_to(list.at.saturating_sub(seen), seen),
                        Key::PageDown => list.move_to(list.at + seen, seen),
                        Key::Home => list.move_to(0, seen),
                        Key::End => list.move_to(usize::MAX, seen),
                        Key::Left => self.step(true),
                        Key::Right => self.step(false),
                        Key::Byte(b' ') => self.copy(i),
                        Key::Byte(byte) if *byte > b' ' => {
                            self.focus = Focus::Path;
                            return self.press(view, key);
                        }
                        _ => {}
                    }
                }
            },
        }
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        let (frames, path) = self.frames();
        for (i, frame) in frames.iter().enumerate() {
            let inside = frame.inside();
            if inside.contains(row, column) {
                let at = self.lists[i].top + row - inside.top;
                if at < self.lists[i].all.len() {
                    self.lists[i].at = at;
                    self.focus = Focus::List(i);
                    self.pane.buttons.at = 0;
                }
                return None;
            }
        }
        if path.contains(row, column) {
            self.focus = Focus::Path;
            self.pane.buttons.at = 0;
        }
        click_button(&mut self.pane, row, column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_has_a_directory_and_a_name() {
        assert_eq!(split(b"/a/bc"), (&b"/a/"[..], &b"bc"[..]));
        assert_eq!(split(b"bc"), (&b""[..], &b"bc"[..]));
        assert_eq!(split(b"/a/"), (&b"/a/"[..], &b""[..]));
    }

    #[test]
    fn the_closest_name_is_found() {
        let mut names = Names {
            all: [&b"."[..], b"..", b"other", b"sub"]
                .map(<[u8]>::to_vec)
                .to_vec(),
            ..Names::default()
        };
        for (start, at) in [(&b"o"[..], 2), (b"p", 3), (b"z", 3), (b"", 0)] {
            names.find(start, 2);
            assert_eq!(names.at, at);
        }
    }
}
