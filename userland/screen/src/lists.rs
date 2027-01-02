//! The list of windows and the list of displays, in which one is chosen.
use crate::{
    displays::Leave,
    format::{self, Place},
    model::{Action, Id, Over, Session},
    prompt::Ask,
};
use bu_mux::{cell::Glyph, text};

/// A window, or the blank one.
type Choice = Option<Id>;

#[derive(Default)]
pub struct Windows {
    pub chosen: Choice,
    top: usize,
    /// The latest one first, and windows within groups too.
    pub latest: bool,
    pub nested: bool,
    /// What the region showed before the list, and the other window then: it shows the blank window now.
    back: Option<(Choice, Choice)>,
    pub group: Option<Id>,
    /// What is looked for, and whether it is being typed.
    pub wanted: String,
    pub typing: bool,
    /// The digits of a number so far.
    digits: String,
    /// The line that the mouse pointed to.
    pointed: Option<usize>,
    /// It is all that a window has to show, and stays.
    fixed: bool,
}

#[derive(Default)]
pub struct Displays {
    at: usize,
    top: usize,
}

/// What a key of a list does. What was typed can be the sequence of an arrow.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Move {
    By(isize),
    Page(isize),
    Half(isize),
    First,
    Last,
    Key(u8),
}

fn movement(typed: &[u8]) -> (Move, usize) {
    let keys: [(&[u8], Move); 10] = [
        (b"\x1b[A", Move::By(-1)),
        (b"\x1bOA", Move::By(-1)),
        (b"\x1b[B", Move::By(1)),
        (b"\x1bOB", Move::By(1)),
        (b"\x1b[5~", Move::Page(-1)),
        (b"\x1b[6~", Move::Page(1)),
        (b"\x1b[1~", Move::First),
        (b"\x1b[4~", Move::Last),
        (b"\x1b[C", Move::By(0)),
        (b"\x1b[D", Move::By(0)),
    ];
    if let Some((bytes, found)) = keys.iter().find(|(bytes, _)| typed.starts_with(bytes)) {
        return (*found, bytes.len());
    }
    let found = match typed[0] {
        b'k' | 16 => Move::By(-1),
        b'j' | 14 => Move::By(1),
        1 => Move::First,
        5 => Move::Last,
        21 => Move::Half(-1),
        4 => Move::Half(1),
        2 => Move::Page(-1),
        6 => Move::Page(1),
        key => Move::Key(key),
    };
    (found, 1)
}

fn moved(at: usize, count: usize, rows: usize, to: Move) -> usize {
    let by = match to {
        Move::By(by) => by,
        Move::Page(by) => by * rows as isize,
        Move::Half(by) => by * (rows / 2) as isize,
        Move::First => return 0,
        Move::Last => return count.saturating_sub(1),
        Move::Key(_) => 0,
    };
    at.saturating_add_signed(by).min(count.saturating_sub(1))
}

/// Keep a line in the rows that are shown.
fn scrolled(top: usize, at: usize, rows: usize) -> usize {
    top.min(at).max((at + 1).saturating_sub(rows))
}

impl Windows {
    pub fn point(&mut self, y: usize) {
        let above = self.above();
        if y >= above {
            self.pointed = Some(y - above + self.top);
        }
    }

    /// What a window of the kind group shows: the windows in it.
    pub fn of_group(group: Option<Id>) -> Self {
        Self {
            group,
            fixed: true,
            ..Self::default()
        }
    }

    /// The rows before the first window.
    fn above(&self) -> usize {
        if self.group.is_some() {
            3
        } else {
            2
        }
    }
}

impl Displays {
    pub fn point(&mut self, y: usize) {
        if y >= 2 {
            self.at = y - 2 + self.top;
        }
    }
}

impl Session {
    /// The windows of a list in their order, each with how deep in groups it is.
    pub fn listed(&self, list: &Windows) -> Vec<(Choice, usize)> {
        let mut out = Vec::new();
        self.listed_within(list, list.group, 0, &mut out);
        out
    }

    fn listed_within(
        &self,
        list: &Windows,
        group: Option<Id>,
        depth: usize,
        out: &mut Vec<(Choice, usize)>,
    ) {
        let mut windows = self.in_order();
        if list.latest {
            windows.sort_by_key(|window| std::cmp::Reverse(window.used));
        }
        for window in windows.into_iter().filter(|window| window.group == group) {
            out.push((Some(window.id), depth));
            if window.is_group && list.nested && depth < 20 {
                self.listed_within(list, Some(window.id), depth + 1, out);
            }
        }
    }

    pub fn show_windows(&mut self, id: Id, blank: bool, latest: bool, nested: bool) {
        let Some(display) = self.displays.get(&id) else {
            return;
        };
        let region = display.region();
        if region.w < 10 || region.h < 6 {
            return self.tell(id, "Window size too small for window list page");
        }
        let chosen = region.window;
        let group = self.window(chosen).and_then(|window| window.group);
        let list = Windows {
            chosen: chosen.or(display.other),
            latest,
            nested,
            back: blank.then_some((chosen, display.other)),
            group,
            ..Windows::default()
        };
        if blank && chosen.is_some() {
            self.show_window(id, None);
        }
        if let Some(display) = self.displays.get_mut(&id) {
            display.region_mut().over.push(Over::Windows(list));
            display.dirty = true;
        }
    }

    /// The rows of the list, which of them is chosen, and where the cursor is.
    pub fn draw_windows(
        &self,
        display: Id,
        list: &Windows,
        w: usize,
        h: usize,
        focus: bool,
    ) -> (Vec<Vec<Glyph>>, Option<usize>) {
        let place = Place {
            display: Some(display),
            width: Some(w),
            focus,
            ..Place::of(None)
        };
        let mut rows = Vec::new();
        let user = self
            .displays
            .get(&display)
            .map_or(0, |display| display.user);
        if let Some(group) = self.window(list.group) {
            rows.push(format::glyphs(
                &format!("Group: {}", self.title_for(user, group)),
                Default::default(),
            ));
        }
        rows.extend([self.expand(place, &self.settings.list_title).0, Vec::new()]);
        let above = rows.len();
        let all = self.listed(list);
        let at = all.iter().position(|(window, _)| *window == list.chosen);
        let room = h.saturating_sub(above + 1).max(1);
        let top = scrolled(list.top, at.unwrap_or(0), room);
        for (window, depth) in all.iter().skip(top).take(room) {
            let base = if *window == list.chosen {
                format::STANDOUT
            } else {
                self.window(*window)
                    .map_or_else(Default::default, |window| {
                        self.noticed(window, Default::default())
                    })
            };
            let mut row = format::glyphs(&"  ".repeat(*depth), base);
            row.extend(
                self.expand(
                    Place {
                        window: *window,
                        base,
                        ..place
                    },
                    &self.settings.list_string,
                )
                .0,
            );
            row.truncate(w);
            rows.push(row);
        }
        rows.resize(h.saturating_sub(1), Vec::new());
        if list.typing {
            rows.push(format::glyphs(
                &format!("Search: {}", list.wanted),
                format::STANDOUT,
            ));
        }
        (rows, at.map(|at| at - top + above))
    }

    /// The answer is how many bytes were a key.
    pub fn windows_key(&mut self, id: Id, typed: &[u8]) -> usize {
        self.dirty(id);
        let Some(display) = self.displays.get_mut(&id) else {
            return 1;
        };
        let user = display.user;
        let region = display.region_mut();
        let height = region.h;
        let Some(Over::Windows(mut list)) = region.over.pop() else {
            return 1;
        };
        let rows = height.saturating_sub(list.above() + 1).max(1);
        let all = self.listed(&list);
        let mut at = all
            .iter()
            .position(|(window, _)| *window == list.chosen)
            .unwrap_or(0);
        if let Some(pointed) = list.pointed.take() {
            at = pointed.min(all.len().saturating_sub(1));
        }
        let (to, length) = movement(typed);
        let mut stays = true;
        let mut then: Option<Action> = None;
        let mut enters = None;
        if list.typing {
            let part = text::from_bytes(
                &typed[..match typed[0] {
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => 1,
                }
                .min(typed.len())],
            );
            match typed[0] {
                b'\r' | b'\n' => {
                    list.typing = false;
                    at = self
                        .found(
                            user,
                            &all,
                            &list.wanted,
                            (at + all.len()).saturating_sub(1),
                            true,
                        )
                        .unwrap_or(at);
                }
                27 | 7 => list.typing = false,
                8 | 127 => {
                    list.wanted.pop();
                }
                0..32 => {}
                _ => list.wanted.push_str(&part),
            }
            if let Some((window, _)) = all.get(at) {
                list.chosen = *window;
            }
            if let Some(display) = self.displays.get_mut(&id) {
                display.region_mut().over.push(Over::Windows(list));
            }
            return part
                .chars()
                .map(char::len_utf8)
                .sum::<usize>()
                .min(typed.len())
                .max(1);
        }
        match to {
            Move::Key(key) => {
                if !key.is_ascii_digit() {
                    list.digits.clear();
                }
                match key {
                    7 | 27 => {
                        stays = list.fixed;
                        if let Some((window, other)) = list
                            .back
                            .filter(|(window, _)| self.window(*window).is_some())
                        {
                            self.show_window(id, window);
                            if let Some(display) = self.displays.get_mut(&id) {
                                display.other = other;
                            }
                        }
                    }
                    b' ' | b'\r' | b'\n' => {
                        stays = false;
                        enters = all.get(at).map(|(window, _)| *window);
                        // A group is opened, not shown.
                        if let Some(group) = enters
                            .flatten()
                            .and_then(|id| self.windows.get(&id))
                            .filter(|window| window.is_group)
                        {
                            (list.group, stays, enters, at) = (Some(group.id), true, None, 0);
                        }
                    }
                    b'0'..=b'9' => {
                        list.digits.push(char::from(key));
                        let of = |digits: &str| {
                            digits
                                .parse()
                                .ok()
                                .and_then(|number| self.numbered(number))
                                .and_then(|window| {
                                    all.iter().position(|(id, _)| *id == Some(window.id))
                                })
                        };
                        at = of(&list.digits).unwrap_or_else(|| {
                            list.digits = char::from(key).to_string();
                            of(&list.digits).unwrap_or(at)
                        });
                    }
                    b'/' => {
                        list.typing = true;
                        list.wanted.clear();
                    }
                    b'n' | b'N' => {
                        at = self
                            .found(user, &all, &list.wanted, at, key == b'n')
                            .unwrap_or(at)
                    }
                    b'm' => list.latest = !list.latest,
                    b'g' => list.nested = !list.nested,
                    b'a' => {
                        (list.nested, list.group) = (true, None);
                    }
                    8 | 127 => {
                        if let Some(group) = list.group {
                            (list.chosen, list.group) = (
                                Some(group),
                                self.windows.get(&group).and_then(|group| group.group),
                            );
                            at = usize::MAX;
                        }
                    }
                    b',' | b'.' => {
                        let other = if key == b',' {
                            at.checked_sub(1)
                        } else {
                            Some(at + 1)
                        }
                        .and_then(|at| all.get(at))
                        .and_then(|(window, _)| *window);
                        if let (Some(own), Some(other)) =
                            (all.get(at).and_then(|(window, _)| *window), other)
                        {
                            self.swap_numbers(own, other);
                            at = usize::MAX;
                        }
                    }
                    b'K' => {
                        if let Some((Some(window), _)) = all.get(at) {
                            then = Some(Action {
                                name: "kill",
                                words: Vec::new(),
                            });
                            list.chosen = Some(*window);
                        }
                    }
                    _ => {}
                }
            }
            to => {
                list.digits.clear();
                at = moved(at, all.len(), rows, to);
            }
        }
        if let Some((window, _)) = all.get(at) {
            if !matches!(to, Move::Key(8 | 127 | b',' | b'.')) {
                list.chosen = *window;
            }
        }
        let all = self.listed(&list);
        if !all.iter().any(|(window, _)| *window == list.chosen) {
            list.chosen = all.first().and_then(|(window, _)| *window);
        }
        list.top = scrolled(
            list.top,
            all.iter()
                .position(|(window, _)| *window == list.chosen)
                .unwrap_or(0),
            rows,
        );
        let (chosen, back) = (list.chosen, list.back);
        if stays {
            if let Some(display) = self.displays.get_mut(&id) {
                display.region_mut().over.push(Over::Windows(list));
            }
        }
        if let Some(window) = enters {
            self.show_window(id, window);
            // Nothing was left for the window that was there before the list.
            if let (Some((_, other)), Some(display)) = (
                back.filter(|(before, _)| *before == window),
                self.displays.get_mut(&id),
            ) {
                display.other = other;
            }
        }
        if let Some(action) = then {
            let what = self.window(chosen).map_or(String::new(), |window| {
                format!(
                    "Really kill window {} ({}) [y/n]",
                    window.number,
                    self.title_for(user, window)
                )
            });
            self.ask(id, &what, Ask::Sure(action, chosen), "");
        }
        length
    }

    fn found(
        &self,
        user: usize,
        all: &[(Choice, usize)],
        wanted: &str,
        from: usize,
        forward: bool,
    ) -> Option<usize> {
        let count = all.len();
        (1..=count)
            .map(|by| {
                if forward {
                    (from + by) % count
                } else {
                    (from + count - by % count) % count
                }
            })
            .find(|&at| {
                self.window(all[at].0).is_some_and(|window| {
                    self.title_for(user, window)
                        .to_lowercase()
                        .contains(&wanted.to_lowercase())
                })
            })
    }

    pub fn show_displays(&mut self, id: Id) {
        let at = self
            .displays
            .keys()
            .rev()
            .position(|own| *own == id)
            .unwrap_or(0);
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let region = display.region();
        if region.w < 10 || region.h < 5 {
            return self.tell(id, "Window size too small for displays page");
        }
        display.region_mut().over.push(Over::Displays(Displays {
            at,
            ..Displays::default()
        }));
        display.dirty = true;
    }

    pub fn draw_displays(
        &self,
        user: usize,
        list: &Displays,
        w: usize,
        h: usize,
    ) -> (Vec<Vec<Glyph>>, Option<usize>) {
        let room = h.saturating_sub(4).max(1);
        let at = list.at.min(self.displays.len().saturating_sub(1));
        let top = scrolled(list.top, at, room);
        let mut rows: Vec<Vec<Glyph>> = [
            "term-type   size         user interface           window       Perms",
            "---------- ------- ---------- ----------------- ----------     -----",
        ]
        .iter()
        .map(|line| format::glyphs(line, Default::default()))
        .collect();
        for (number, display) in self
            .displays
            .values()
            .rev()
            .enumerate()
            .skip(top)
            .take(room)
        {
            let window = self.window(display.window());
            let name = window.map_or(" -".to_owned(), |window| {
                format!(
                    "{:>2}({})",
                    window.number,
                    text::first_columns(self.title_for(user, window), 10)
                )
            });
            let line = format!(
                " {:<10} {:>3}x{:<3} {:>10}@{:<16}{} {name:<14} {}",
                text::first_columns(&display.term, 10),
                display.w,
                display.h,
                self.users[display.user].name,
                text::first_columns(&display.tty, 16),
                "nb",
                self.permissions(display.user, display.window())
            );
            rows.push(format::glyphs(
                &line,
                if number == at {
                    format::STANDOUT
                } else {
                    Default::default()
                },
            ));
        }
        rows.resize(h.saturating_sub(1), Vec::new());
        rows.push(format::glyphs(
            &crate::overlay::centered(w, "[Press Space to refresh; Return to end.]")
                .chars()
                .take(w - 1)
                .collect::<String>(),
            Default::default(),
        ));
        // What is cut off is marked.
        for row in rows.iter_mut().filter(|row| row.len() > w) {
            row.truncate(w - 1);
            row.push(Glyph::new('$', Default::default()));
        }
        (rows, Some(at - top + 2))
    }

    pub fn displays_key(&mut self, id: Id, typed: &[u8]) -> usize {
        self.dirty(id);
        let ids: Vec<Id> = self.displays.keys().rev().copied().collect();
        let Some(display) = self.displays.get_mut(&id) else {
            return 1;
        };
        let region = display.region_mut();
        let rows = region.h.saturating_sub(4).max(1);
        let Some(Over::Displays(list)) = region.over.last_mut() else {
            return 1;
        };
        let at = list.at.min(ids.len() - 1);
        let (to, length) = movement(typed);
        match to {
            Move::Key(7 | 27 | b'\r' | b'\n') => {
                region.over.pop();
            }
            Move::Key(key @ (b'd' | b'D')) => {
                let user = display.user;
                if self
                    .displays
                    .get(&ids[at])
                    .is_some_and(|other| other.user == user)
                    || user == 0
                {
                    self.detach(
                        ids[at],
                        if key == b'D' {
                            Leave::Power
                        } else {
                            Leave::Detached
                        },
                    );
                }
            }
            Move::Key(_) => {}
            to => {
                list.at = moved(at, ids.len(), rows, to);
                list.top = scrolled(list.top, list.at, rows);
            }
        }
        length
    }
}
