//! The list of one folder, and the windows over it.
use crate::{
    grid::{style, Grid, Role},
    item::*,
    options::{Graph, View},
    text::{self, count, crop, grouped, size, visible, width},
    tree::{Column, Id, Tree, NONE},
    ui,
};
use bu_time::Zone;
use std::cell::Cell;

pub enum Window {
    /// The item that is selected; `link` is the first line of the second tab.
    Item {
        links: bool,
        link: usize,
    },
    Help {
        tab: usize,
        from: usize,
    },
    Message(&'static str),
    /// A folder could not be read again.
    Lost {
        path: Vec<u8>,
        reason: String,
    },
    Quit,
    Delete {
        choice: usize,
    },
    Deleting {
        path: Vec<u8>,
    },
    /// Something could not be deleted.
    Failed {
        path: Vec<u8>,
        reason: String,
        choice: usize,
    },
}

pub struct Page {
    pub view: View,
    pub imported: bool,
    /// What `[read-only]` stands for.
    pub read_only: bool,
    pub folder: Id,
    /// The lines. None is the way to the folder above.
    pub list: Vec<Option<Id>>,
    pub selected: usize,
    first: usize,
    /// The list is new, or its height is.
    is_new: bool,
    /// The size of the largest item in the list, which has the longest bar.
    largest: u64,
    pub window: Option<Window>,
    zone: Zone,
}

const KEYS: [(&str, &str); 19] = [
    ("up, k", "one line up"),
    ("down, j", "one line down"),
    ("right, l", "into the folder; also with Enter"),
    ("left, h, <", "back to the folder above"),
    ("n", "sort by name; again turns the order"),
    ("s", "sort by size; again turns the order"),
    ("C", "sort by items; again turns the order"),
    ("M", "sort by the last change, with -e"),
    ("t", "folders before files, or not"),
    ("a", "space on the disk, or length of files"),
    ("g", "bar, share, both, or none"),
    ("c", "show or hide the number of items"),
    ("m", "show or hide the last change, with -e"),
    ("e", "show or hide hidden and excluded items"),
    ("i", "more about this item"),
    ("d", "delete this item"),
    ("r", "read this folder again"),
    ("b", "open a shell in this folder"),
    ("q", "leave"),
];
const FORMAT: [(&str, &str); 14] = [
    ("", "A line has a mark, the size, a bar, and the name."),
    ("", "The longest bar is that of the largest item here."),
    ("", "A folder has a slash before its name."),
    ("", ""),
    ("!", "it could not be read"),
    (".", "something in it could not be read"),
    ("<", "a pattern or a cache tag leaves it out"),
    (">", "it is on another file system"),
    ("^", "it is on a file system of the kernel"),
    ("@", "it is neither a file nor a folder"),
    ("H", "it has more names, and counts only once"),
    ("e", "it is an empty folder"),
    ("", ""),
    ("", "A share is that of the folder that is open."),
];
const ABOUT: [&str; 7] = [
    "",
    "ncdu of Wonderland",
    "",
    "It shows what takes the space on a disk.",
    "",
    "Written in Rust, with the interface of ncdu 1.22.",
    "Its manual page is ncdu(1).",
];
/// The lines of the help that fit in its window.
const HELP_ROWS: usize = 10;
/// The lines of the second tab about an item.
pub const LINK_ROWS: usize = 6;

impl Page {
    pub fn new(view: View, imported: bool, folder: Id) -> Self {
        Self {
            read_only: !imported && view.delete == Some(false),
            view,
            imported,
            folder,
            list: Vec::new(),
            selected: 0,
            first: 0,
            is_new: true,
            largest: 0,
            window: None,
            zone: Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc()),
        }
    }

    pub fn item(&self) -> Option<Id> {
        self.list.get(self.selected).copied().flatten()
    }
    fn amount(&self, tree: &Tree, id: Id) -> u64 {
        match self.view.apparent {
            true => tree.size(id),
            false => tree.disk(id),
        }
    }

    /// Make the list again, and stay on this item if it is still there.
    pub fn load(&mut self, tree: &Tree, keep: Option<Id>) {
        let is_shown = |&id: &Id| {
            let name = tree.name(id);
            let is_hidden = name.starts_with(b".") || name.ends_with(b"~");
            self.view.hidden || !(is_hidden || tree.flags(id) & EXCLUDED != 0)
        };
        let mut items: Vec<Id> = tree.children(self.folder).filter(is_shown).collect();
        tree.sort(&mut items, self.view.sort);
        self.largest = items
            .iter()
            .map(|&id| self.amount(tree, id))
            .max()
            .unwrap_or(0);
        self.list.clear();
        if tree.parent(self.folder).is_some() {
            self.list.push(None);
        }
        self.list.extend(items.into_iter().map(Some));
        let kept = keep.and_then(|id| self.list.iter().position(|&i| i == Some(id)));
        self.selected = kept.unwrap_or(0);
        self.is_new = true;
    }
    pub fn select(&mut self, line: usize) {
        self.selected = line.min(self.list.len().saturating_sub(1));
    }

    fn scroll(&mut self, height: usize) {
        let height = height.max(1);
        let is_seen = (self.first..self.first + height).contains(&self.selected);
        if std::mem::take(&mut self.is_new) {
            self.first = self.selected.saturating_sub(height / 2);
            self.first = self.first.min(self.list.len().saturating_sub(height));
        } else if !is_seen {
            let last = (self.selected + 1).saturating_sub(height);
            self.first = self.first.clamp(last, self.selected.max(last));
        }
    }
    /// Another size of the terminal. The list stays, unless the line that is selected got lost.
    pub fn resized(&mut self, height: usize) {
        self.is_new |= !(self.first..self.first + height.max(1)).contains(&self.selected);
    }

    pub fn grid(&mut self, tree: &Tree, rows: usize, columns: usize) -> Grid {
        let scheme = self.view.scheme;
        let mut grid = Grid::new(rows, columns, scheme);
        let mark = match (self.imported, self.read_only) {
            (true, _) => "[imported]",
            (_, true) => "[read-only]",
            _ => "",
        };
        // The folder at the top has no line that could say so.
        let mark = match tree.flags(self.folder) & ERROR != 0 {
            true => format!("[incomplete]{mark}"),
            false => mark.into(),
        };
        ui::header(&mut grid, scheme, &mark);
        let path = crop(
            &visible(&tree.path(self.folder), 0),
            columns.saturating_sub(8),
        );
        let at = grid.put(1, 3, Role::Text, " ");
        let at = grid.put(1, at, Role::Folder, &path);
        grid.put(1, at, Role::Text, " ");
        let height = rows.saturating_sub(3);
        self.scroll(height);
        let total = self.amount(tree, self.folder);
        for (i, &line) in self.list.iter().enumerate().skip(self.first).take(height) {
            self.line(
                &mut grid,
                tree,
                2 + i - self.first,
                line,
                i == self.selected,
                total,
            );
        }
        self.footer(&mut grid, tree);
        grid.cursor = (3 + self.selected - self.first, 1);
        if let Some(window) = &self.window {
            self.over(&mut grid, tree, window);
        }
        grid
    }

    fn footer(&self, grid: &mut Grid, tree: &Tree) {
        let Some(row) = grid.rows.checked_sub(1) else {
            return;
        };
        grid.fill(
            row,
            0,
            grid.columns,
            style(self.view.scheme, Role::Bar, false),
        );
        if self.list.is_empty() {
            grid.put(row, 0, Role::Bar, " No items to display.");
            return;
        }
        let mut at = 0;
        let parts = [
            (
                " Total disk usage: ",
                tree.disk(self.folder),
                !self.view.apparent,
            ),
            (
                " Apparent size: ",
                tree.size(self.folder),
                self.view.apparent,
            ),
        ];
        for (i, (label, bytes, is_used)) in parts.into_iter().enumerate() {
            if i > 0 {
                at = grid.put(row, at, Role::Bar, "  ");
            }
            at = match is_used {
                true => grid.put(row, at, Role::BarBold, &label.replacen(' ', "*", 1)),
                false => grid.put(row, at, Role::Bar, label),
            };
            let (number, unit) = size(bytes, self.view.si);
            at = grid.put(row, at, Role::BarNumber, &number);
            at = grid.put(row, at, Role::Bar, &unit);
        }
        at = grid.put(row, at, Role::Bar, "   Items: ");
        grid.put(
            row,
            at,
            Role::BarNumber,
            &tree.items(self.folder).to_string(),
        );
    }

    fn flag(tree: &Tree, id: Id) -> &'static str {
        let flags = tree.flags(id);
        let is_empty = tree.folder(id).is_some_and(|f| f.items == 0);
        for (flag, mark) in [
            (EXCLUDED, "<"),
            (OTHER_SYSTEM, ">"),
            (KERNEL_SYSTEM, "^"),
            (ERROR, "!"),
            (ERROR_BELOW, "."),
            (LINKED, "H"),
            (SPECIAL, "@"),
        ] {
            if flags & flag != 0 {
                return mark;
            }
        }
        if is_empty {
            "e"
        } else {
            " "
        }
    }

    fn line(
        &self,
        grid: &mut Grid,
        tree: &Tree,
        row: usize,
        line: Option<Id>,
        selected: bool,
        total: u64,
    ) {
        let look = |role| style(self.view.scheme, role, selected);
        let at = Cell::new(0);
        let put = |grid: &mut Grid, role, text: &str| {
            at.set(grid.write(row, at.get(), look(role), text));
        };
        let blank = |columns| " ".repeat(columns);
        let amount = line.map(|id| self.amount(tree, id));
        put(
            grid,
            Role::Flag,
            line.map_or(" ", |id| Self::flag(tree, id)),
        );
        put(grid, Role::Text, " ");
        match amount.map(|bytes| size(bytes, self.view.si)) {
            Some((number, unit)) => {
                put(grid, Role::Number, &number);
                // The columns stay where they are with the shorter units too.
                let room = 9_usize.saturating_sub(number.len());
                put(grid, Role::Text, &format!("{unit:<room$}"));
            }
            None => put(grid, Role::Text, &blank(9)),
        }
        put(grid, Role::Text, " ");
        let bar = (grid.columns / 7).max(10);
        if self.view.graph || self.view.percent {
            put(grid, Role::Text, if line.is_some() { "[" } else { " " });
            if self.view.percent {
                match amount {
                    Some(bytes) => {
                        let share = if total == 0 {
                            0.
                        } else {
                            bytes as f64 * 100. / total as f64
                        };
                        put(grid, Role::Number, &format!("{share:5.1}"));
                        put(grid, Role::Text, "%");
                    }
                    None => put(grid, Role::Text, &blank(6)),
                }
            }
            if self.view.graph {
                if self.view.percent {
                    put(grid, Role::Text, " ");
                }
                let drawn = match amount {
                    Some(bytes) => self.bar(bytes, bar),
                    None => blank(bar),
                };
                put(grid, Role::Graph, &drawn);
            }
            put(grid, Role::Text, if line.is_some() { "] " } else { "  " });
        }
        if self.view.items {
            match line.map_or(0, |id| tree.items(id)) {
                0 => put(grid, Role::Text, &blank(6)),
                items => put(grid, Role::Number, &count(items)),
            }
            put(grid, Role::Text, " ");
        }
        if self.view.changed && tree.has_extended() {
            // The way up has the time of the folder that it leads to.
            let id = line.or_else(|| tree.parent(self.folder)).unwrap_or(NONE);
            let time = match (id != NONE).then(|| tree.newest(id)).flatten() {
                Some(time) => text::time(&self.zone, time),
                None => "no mtime".into(),
            };
            let time: String = format!("{time:>25}").chars().take(25).collect();
            put(grid, Role::Text, &format!(" {time} "));
        }
        let Some(id) = line else {
            put(grid, Role::Folder, "/..");
            return grid.fill(row, at.get(), grid.columns, look(Role::Text));
        };
        let role = match tree.folder(id) {
            Some(_) => {
                put(grid, Role::Folder, "/");
                Role::Folder
            }
            None => {
                put(grid, Role::Text, " ");
                Role::Text
            }
        };
        let name = visible(tree.name(id), at.get());
        let room = grid.columns.saturating_sub(at.get());
        put(grid, role, &crop(&name, room));
        grid.fill(row, at.get(), grid.columns, look(Role::Text));
    }

    /// A bar of so many columns. The recordings show that a column stands for a whole number of
    /// bytes, so that an item that is nearly as large as the largest one can have a full bar.
    fn bar(&self, bytes: u64, columns: usize) -> String {
        let steps = match self.view.style {
            Graph::Hash => 1,
            Graph::Half => 2,
            Graph::Eighth => 8,
        };
        let (bytes, largest) = (u128::from(bytes), u128::from(self.largest.max(1)));
        let (columns_, steps_) = (columns as u128, steps as u128);
        let full = match largest / columns_ {
            0 => bytes * steps_ * columns_ / largest,
            column => bytes * steps_ / column,
        };
        let full = full.min(columns_ * steps_);
        let full = full as usize;
        let (cells, rest) = (full / steps, full % steps);
        let mut bar = match self.view.style {
            Graph::Hash => "#",
            _ => "\u{2588}",
        }
        .repeat(cells);
        const PARTS: [&str; 8] = [
            "", "\u{258f}", "\u{258e}", "\u{258d}", "\u{258c}", "\u{258b}", "\u{258a}", "\u{2589}",
        ];
        bar.push_str(PARTS[rest * 8 / steps]);
        let left = columns - width(&bar);
        bar + &" ".repeat(left)
    }

    fn over(&self, grid: &mut Grid, tree: &Tree, window: &Window) {
        match window {
            Window::Item { links, link } => {
                if let Some(id) = self.item() {
                    self.about(grid, tree, id, links.then_some(*link));
                }
            }
            Window::Help { tab, from } => help(grid, *tab, *from),
            Window::Message(text) => {
                let (top, left) = grid.window(6, 60, "Message");
                grid.put(top + 2, left + 2, Role::Text, text);
                grid.put(top + 4, left + 33, Role::Text, "Press any key to continue");
            }
            Window::Lost { path, reason } => ui::lost(grid, path, reason),
            Window::Quit => {
                let (top, left) = grid.window(4, 30, "ncdu confirm quit");
                grid.put(top + 2, left + 2, Role::Text, "Really quit? (y/N)");
            }
            Window::Delete { choice } => {
                let Some(id) = self.item() else { return };
                let (top, left) = grid.window(6, 60, "Confirm delete");
                let text = "Are you sure you want to delete \"";
                let at = grid.put(top + 1, left + 2, Role::Text, text);
                let at = grid.put(
                    top + 1,
                    at,
                    Role::Text,
                    &crop(&visible(tree.name(id), at), 21),
                );
                let end = if tree.folder(id).is_some() {
                    "\""
                } else {
                    "\"?"
                };
                grid.put(top + 1, at, Role::Text, end);
                if tree.folder(id).is_some() {
                    grid.put(top + 2, left + 18, Role::Text, "and all of its contents?");
                }
                let choices = [(15, "yes"), (24, "no"), (31, "don't ask me again")];
                choose(grid, top + 4, left, &choices, *choice);
            }
            Window::Deleting { path } => {
                let (top, left) = grid.window(6, 60, "Deleting...");
                let path = crop(&visible(path, 0), 56);
                grid.put(top + 1, left + 2, Role::Text, &path);
                let at = grid.put(top + 4, left + 41, Role::Text, "Press ");
                let at = grid.put(top + 4, at, Role::Key, "q");
                grid.put(top + 4, at, Role::Text, " to abort");
            }
            Window::Failed {
                path,
                reason,
                choice,
            } => {
                let (top, left) = grid.window(6, 60, "Error!");
                let path = crop(&visible(path, 0), 42);
                let at = grid.put(top + 1, left + 2, Role::Text, "Can't delete ");
                let at = grid.put(top + 1, at, Role::Text, &path);
                grid.put(top + 1, at, Role::Text, ":");
                grid.put(top + 2, left + 4, Role::Text, &crop(reason, 54));
                let choices = [(14, "abort"), (23, "ignore"), (33, "ignore all")];
                choose(grid, top + 4, left, &choices, *choice);
            }
        }
    }

    /// More about an item, or the other names that it has.
    fn about(&self, grid: &mut Grid, tree: &Tree, id: Id, link: Option<usize>) {
        let (top, left) = grid.window(11, 60, "Item info");
        let others = tree.other_links(id);
        if !others.is_empty() {
            tabs(grid, top, left, &["Info", "Links"], link.is_some().into());
        }
        let at = grid.put(top + 9, left + 31, Role::Text, "Press ");
        let at = grid.put(top + 9, at, Role::Key, "i");
        grid.put(top + 9, at, Role::Text, " to hide this window");
        if let Some(link) = link.filter(|_| !others.is_empty()) {
            for (row, &other) in others.iter().skip(link).take(LINK_ROWS).enumerate() {
                let path = crop(&visible(&tree.path(other), 0), 54);
                grid.put(top + 2 + row, left + 3, Role::Text, &path);
            }
            if others.len() > link + LINK_ROWS {
                grid.put(top + 8, left + 25, Role::Text, "-- more --");
            }
            return;
        }
        let mut label = |row: usize, column: usize, label: &str, value: &str| {
            let at = grid.put(top + row, left + column, Role::Bold, label);
            grid.put(top + row, at + 1, Role::Text, value);
        };
        let folder = tree.parent(id).map(|p| tree.path(p)).unwrap_or_default();
        for (row, name, value) in [(2, "Name:", tree.name(id)), (3, "Path:", &folder)] {
            label(row, 3, name, &crop(&visible(value, 0), 49));
        }
        match tree.extended(id) {
            Some(more) => {
                label(4, 3, "Mode:", &bu_sys::mode_string(more.mode));
                label(4, 21, "UID:", &more.uid.to_string());
                label(4, 33, "GID:", &more.gid.to_string());
                label(5, 3, "Last modified:", &text::time(&self.zone, more.mtime));
            }
            None => {
                let kind = match tree.flags(id) {
                    flags if flags & DIRECTORY != 0 => "Directory",
                    flags if flags & SPECIAL != 0 => "Other",
                    _ => "File",
                };
                label(4, 3, "Type:", kind);
            }
        }
        let sizes = [
            (6, "   Disk usage:", tree.disk(id)),
            (7, "Apparent size:", tree.size(id)),
        ];
        for (row, name, bytes) in sizes {
            let at = grid.put(top + row, left + 3, Role::Bold, name);
            let (number, unit) = size(bytes, self.view.si);
            let at = grid.put(top + row, at + 1, Role::Number, &number);
            let at = grid.put(top + row, at, Role::Text, &format!("{unit} ("));
            let at = grid.put(top + row, at, Role::Number, &grouped(bytes));
            grid.put(top + row, at, Role::Text, " B)");
        }
    }
}

/// The names of the pages of a window, in its first row.
fn tabs(grid: &mut Grid, top: usize, left: usize, names: &[&str], open: usize) {
    let long: usize = names.iter().map(|name| name.len() + 5).sum();
    let mut at = left + 60 - long;
    for (i, name) in names.iter().enumerate() {
        let (key, text) = match i == open {
            true => (Role::BarKey, Role::Bar),
            false => (Role::Key, Role::Text),
        };
        at = grid.put(top, at, key, &(i + 1).to_string());
        at = grid.put(top, at, text, &format!(":{name}")) + 3;
    }
}

fn choose(grid: &mut Grid, row: usize, left: usize, choices: &[(usize, &str)], choice: usize) {
    for (i, &(column, text)) in choices.iter().enumerate() {
        let role = if i == choice {
            Role::Chosen
        } else {
            Role::Text
        };
        grid.put(row, left + column, role, text);
    }
}

/// How far a page of the help can go down.
pub fn help_end(tab: usize) -> usize {
    [KEYS.len(), FORMAT.len(), ABOUT.len()][tab].saturating_sub(HELP_ROWS)
}

fn help(grid: &mut Grid, tab: usize, from: usize) {
    let (top, left) = grid.window(15, 60, "ncdu help");
    tabs(grid, top, left, &["Keys", "Format", "About"], tab);
    let lines = from..from + HELP_ROWS;
    match tab {
        0 | 1 => {
            let (rows, role, indent) = match tab {
                0 => (&KEYS[..], Role::Key, 13),
                _ => (&FORMAT[..], Role::Flag, 4),
            };
            for (i, (key, text)) in rows.iter().skip(from).take(lines.len()).enumerate() {
                let row = top + 2 + i;
                let column = left + if key.is_empty() { 3 } else { indent + 2 };
                grid.put(row, left + indent - key.len(), role, key);
                grid.put(row, column, Role::Text, text);
            }
        }
        _ => {
            for (i, text) in ABOUT.iter().enumerate() {
                let role = if i == 1 { Role::Bold } else { Role::Text };
                grid.put(top + 1 + i, left + 5, role, text);
            }
        }
    }
    if from < help_end(tab) {
        grid.put(top + 12, left + 25, Role::Text, "-- more --");
    }
    let at = grid.put(top + 13, left + 42, Role::Text, "Press ");
    let at = grid.put(top + 13, at, Role::Key, "q");
    grid.put(top + 13, at, Role::Text, " to close");
}

impl Page {
    /// How many lines the second tab has for the item that is selected.
    pub fn links(&self, tree: &Tree) -> Vec<Id> {
        self.item()
            .map(|id| tree.other_links(id))
            .unwrap_or_default()
    }
    /// A key for a column: another one starts in its own order, and the same one turns it.
    pub fn sort_by(&mut self, column: Column, descending: bool) {
        let sort = &mut self.view.sort;
        sort.descending = match sort.column == column {
            true => !sort.descending,
            false => descending,
        };
        sort.column = column;
    }
}
