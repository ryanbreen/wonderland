//! What each key and the mouse do in the list of processes.
use crate::{
    app::{App, Bar, End, FILTER_BAR, MAIN_BAR, SEARCH_BAR},
    fields, list,
    screens::Info,
    settings::Opt,
};
use bu_screen::Key;
use bu_sys::process::{getpriority, setpriority, Scope};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Typing {
    Search,
    Filter,
}
/// Where a search goes on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    First,
    Next,
    Back,
}
pub enum Change {
    Search(Step),
    Filter,
    /// The key ended the typing, and does nothing else.
    Done,
}

/// The text typed into the last row to find lines, or to leave the others out.
#[derive(Default)]
pub struct Finder {
    pub typing: Option<Typing>,
    pub search: String,
    pub found: bool,
    pub filter: String,
    /// The first bytes of a character.
    part: Vec<u8>,
}
impl Finder {
    pub fn start(&mut self, typing: Typing) {
        self.typing = Some(typing);
        self.part.clear();
        self.found = false;
        if typing == Typing::Search {
            self.search.clear();
        }
    }
    /// The labels of the last row while text is typed, and the text.
    pub fn bar(&self) -> Option<(Bar<'static>, &str)> {
        Some(match self.typing? {
            Typing::Search => (&SEARCH_BAR, &self.search),
            Typing::Filter => (&FILTER_BAR, &self.filter),
        })
    }
    /// Take a key while text is typed.
    pub fn key(&mut self, key: &Key) -> Change {
        let typing = self.typing.unwrap_or(Typing::Filter);
        let text = match typing {
            Typing::Search => &mut self.search,
            Typing::Filter => &mut self.filter,
        };
        match key {
            Key::Byte(b @ (b' '..=b'~' | 0x80..)) => {
                self.part.push(*b);
                match std::str::from_utf8(&self.part) {
                    Ok(whole) => {
                        text.push_str(whole);
                        self.part.clear();
                    }
                    Err(e) if e.error_len().is_some() => self.part.clear(),
                    Err(_) => (),
                }
            }
            Key::Backspace | Key::Byte(0x08) => {
                text.pop();
            }
            Key::Function(3) if typing == Typing::Search => return Change::Search(Step::Next),
            Key::Modified(key, 1) if **key == Key::Function(3) && typing == Typing::Search => {
                return Change::Search(Step::Back)
            }
            Key::Escape if typing == Typing::Filter => {
                self.filter.clear();
                self.typing = None;
                return Change::Filter;
            }
            _ => {
                self.typing = None;
                return Change::Done;
            }
        }
        match typing {
            Typing::Search => Change::Search(Step::First),
            Typing::Filter => Change::Filter,
        }
    }
    /// The line that a search leads to, from the one under the bar.
    pub fn find<'a>(
        &mut self,
        step: Step,
        from: usize,
        count: usize,
        text: impl Fn(usize) -> Option<&'a str>,
    ) -> Option<usize> {
        let hit = |n: &usize| text(*n).is_some_and(|t| list::matches(t, &self.search));
        let next = match step {
            Step::First => (0..count).find(hit),
            Step::Next => (from + 1..count).chain(0..count.min(from + 1)).find(hit),
            Step::Back => {
                let before = (0..from.min(count)).rev();
                before.chain((from..count).rev()).find(hit)
            }
        };
        self.found = next.is_some();
        next
    }
}

/// The key that a label at the bottom stands for, when it is clicked.
pub fn pressed(bar: Bar, col: usize) -> Option<Key> {
    let mut end = 0;
    let (name, _) = bar.iter().find(|(name, label)| {
        end += name.len() + label.len();
        col < end
    })?;
    Some(match *name {
        "Enter" => Key::Enter,
        "Esc" => Key::Escape,
        "Space" => Key::Byte(b' '),
        "Del" => Key::Delete,
        "S-F3" => Key::Modified(Key::Function(3).into(), 1),
        name => Key::Function(name.strip_prefix('F')?.parse().ok()?),
    })
}

impl App {
    pub fn key(&mut self, key: Key) -> Result<(), End> {
        let marked = std::mem::take(&mut self.marked);
        if self.finder.typing.is_some() {
            self.type_key(&key);
            return Ok(());
        }
        // What was looked for is followed until the next key.
        if marked {
            self.following = None;
        }
        if let Key::Byte(digit @ b'0'..=b'9') = key {
            self.jump(u32::from(digit - b'0'));
            return Ok(());
        }
        self.number = 0;
        self.bar_hidden = key == Key::Escape;
        let key = match key {
            // The keys of vi, for those whose arrows are far away.
            Key::Modified(inner, 2) => match *inner {
                Key::Byte(b'k') => Key::Up,
                Key::Byte(b'j') => Key::Down,
                Key::Byte(b'h') => Key::Left,
                Key::Byte(b'l') => Key::Right,
                _ => return Ok(()),
            },
            Key::Modified(inner, 1) => match *inner {
                Key::Byte(b'\t') => return self.switch(false),
                Key::Function(6) => Key::Function(6),
                Key::Function(7) => Key::Byte(b'}'),
                Key::Function(8) => Key::Byte(b'{'),
                _ => return Ok(()),
            },
            key => key,
        };
        let rows = self.list_rect(0).rows.saturating_sub(1);
        if matches!(key, Key::Byte(b'$' | 0x05)) {
            self.place.left = self.line_end();
            self.mark(marked);
            return Ok(());
        }
        let left = self.place.left;
        if self.place.key(&key, self.rows.len(), rows) {
            // To the side, the bar stays on its process.
            let same = self.place.left != left || matches!(key, Key::Left);
            self.following = self.following.filter(|_| same);
            self.mark(marked && same);
            return Ok(());
        }
        let Some(key) = command(&key) else {
            return Ok(());
        };
        match key {
            b'q' => return Err(End::Quit),
            0x0c => {
                self.counted();
                self.redraw();
                self.refresh();
            }
            b'\t' => return self.switch(true),
            b'h' => return self.help(),
            b'S' => return self.setup(),
            b'/' => {
                self.finder.start(Typing::Search);
                self.finder.found = marked;
            }
            b'\\' => {
                self.finder.start(Typing::Filter);
                self.finder.found = marked;
            }
            b't' => {
                let screen = self.settings.screen_mut();
                screen.tree ^= true;
                self.selection.turned.clear();
                // The one that was looked for stays in view.
                let follow = self.following;
                if marked {
                    self.following = self.selected().map(|t| t.pid);
                }
                self.arrange();
                self.following = follow;
            }
            b'>' => return self.sort_menu(),
            b'N' => self.sort_by(fields::PID),
            b'P' => self.sort_by(fields::PERCENT_CPU),
            b'M' => self.sort_by(fields::PERCENT_MEM),
            b'T' => self.sort_by(fields::TIME),
            b'I' => {
                self.settings.screen_mut().invert();
                self.arrange();
            }
            b'+' | b'-' => self.turn(self.place.selected),
            b'*' => self.turn_all(),
            b' ' => {
                self.tag(self.place.selected);
                self.following = None;
                let last = self.rows.len().saturating_sub(1);
                self.place.selected = (self.place.selected + 1).min(last);
            }
            b'c' => self.tag_family(),
            b'U' => self.table.tasks.values_mut().for_each(|t| t.tagged = false),
            b'F' => self.following = self.selected().map(|t| t.pid),
            b'H' => {
                self.settings.toggle(Opt::HideUserThreads);
                self.refresh();
            }
            b'K' => self.toggle(Opt::HideKernelThreads),
            b'O' => self.toggle(Opt::HideInContainer),
            b'p' => self.toggle(Opt::ShowProgramPath),
            b'm' => self.toggle(Opt::ShowMergedCommand),
            b'Z' => self.paused ^= true,
            b'#' => self.no_meters ^= true,
            b'u' => return self.user_menu(),
            b'e' => return self.info(Info::Environment),
            b'w' => return self.info(Info::Command),
            b'x' => return self.info(Info::Locks),
            // What follows changes a process, or runs a program.
            _ if self.readonly => (),
            b'l' => return self.info(Info::Files),
            b's' => return self.info(Info::Trace),
            b'k' => return self.signal_menu(),
            b'a' => return self.processor_menu(),
            b'i' => return self.disk_menu(),
            b'Y' => return self.policy_menu(),
            b']' => self.nice(-1),
            b'[' => self.nice(1),
            b'}' => self.group_nice(-1),
            b'{' => self.group_nice(1),
            _ => (),
        }
        Ok(())
    }

    fn type_key(&mut self, key: &Key) {
        match self.finder.key(key) {
            Change::Search(step) => {
                let (rows, tasks) = (&self.rows, &self.table.tasks);
                let text = |n: usize| Some(tasks.get(&rows[n].pid)?.command.text.as_str());
                let found = self
                    .finder
                    .find(step, self.place.selected, rows.len(), text);
                if let Some(row) = found {
                    self.place.selected = row;
                }
            }
            Change::Filter => {
                self.selection.filter.clone_from(&self.finder.filter);
                // The bar goes to the first line that is left, and stays on it.
                let filter = &self.selection.filter;
                let has = |r: &&list::Row| {
                    let task = self.table.tasks.get(&r.pid);
                    task.is_some_and(|t| list::matches(&t.command.text, filter))
                };
                let first = self.rows.iter().find(has).map(|r| r.pid);
                let place = self.selected().map(|t| t.pid);
                let above = self.place.selected.saturating_sub(self.place.top);
                let typing = self.finder.typing.is_some();
                self.finder.found = typing;
                self.arrange();
                // Without a filter again, it stays on its process, at the same height.
                let place = if typing { first } else { place };
                let row = self.rows.iter().position(|r| Some(r.pid) == place);
                if let Some(row) = row {
                    self.place.selected = row;
                    self.place.top = row.saturating_sub(above);
                }
                self.marked = !typing && place.is_some();
            }
            Change::Done => self.marked = self.finder.found,
        }
        // What was found is followed also while text is typed.
        let found = self.marked || self.finder.found;
        self.following = self.selected().filter(|_| found).map(|t| t.pid);
    }

    /// Follow the process under the bar until the next key.
    fn mark(&mut self, on: bool) {
        self.marked = on;
        if on {
            self.following = self.selected().map(|t| t.pid);
        }
    }

    /// Go to the process whose number is typed.
    fn jump(&mut self, digit: u32) {
        if self.number > 1_000_000 {
            self.number = 0;
        }
        self.number = self.number * 10 + digit;
        if let Some(row) = self.rows.iter().position(|r| r.pid == self.number) {
            self.place.selected = row;
            self.following = None;
        }
    }

    /// How far to the side the end of the selected line is.
    fn line_end(&self) -> usize {
        let Some((task, row)) = self.selected().zip(self.rows.get(self.place.selected)) else {
            return 0;
        };
        let mut line = crate::cells::Line::default();
        let view = self.view();
        for &column in &self.settings.screen().columns {
            view.value(&mut line, column, task, &row.guide);
        }
        line.0.len().saturating_sub(self.grid.cols)
    }

    pub fn sort_by(&mut self, field: u16) {
        self.settings.screen_mut().sort_by(field);
        self.arrange();
    }
    fn toggle(&mut self, option: Opt) {
        self.settings.toggle(option);
        self.complete();
    }
    /// Go to the next tab, or to the one before.
    fn switch(&mut self, next: bool) -> Result<(), End> {
        let count = self.settings.screens.len();
        let step = if next { 1 } else { count - 1 };
        self.show_screen((self.settings.active + step) % count);
        Ok(())
    }
    pub fn show_screen(&mut self, n: usize) {
        self.settings.active = n;
        self.complete();
    }

    /// Show what is below a process in the tree, or hide it.
    fn turn(&mut self, row: usize) {
        let Some(row) = self.rows.get(row).filter(|_| self.settings.screen().tree) else {
            return;
        };
        if !self.selection.turned.remove(&row.pid) {
            self.selection.turned.insert(row.pid);
        }
        self.arrange();
    }
    /// The same for all children of the processes that have no parent.
    fn turn_all(&mut self) {
        if !self.settings.screen().tree {
            return;
        }
        let tasks = &self.table.tasks;
        let root = |pid: u32| {
            tasks
                .get(&pid)
                .is_some_and(|t| !tasks.contains_key(&t.parent()))
        };
        let all: Vec<u32> = tasks
            .values()
            .filter(|t| root(t.parent()))
            .map(|t| t.pid)
            .collect();
        // A screen that hides all branches turns them the other way round.
        let hidden = self.settings.screen().collapsed;
        let turned = &mut self.selection.turned;
        let hide = all.iter().any(|pid| turned.contains(pid) == hidden);
        for pid in all {
            if hide != hidden {
                turned.insert(pid);
            } else {
                turned.remove(&pid);
            }
        }
        self.arrange();
    }

    fn tag(&mut self, row: usize) {
        let task = self.rows.get(row).map(|r| r.pid);
        if let Some(task) = task.and_then(|pid| self.table.tasks.get_mut(&pid)) {
            task.tagged ^= true;
        }
    }
    /// Tag a process and all that come from it.
    fn tag_family(&mut self) {
        let mut family: Vec<u32> = self.selected().map(|t| t.pid).into_iter().collect();
        let mut children: std::collections::HashMap<u32, Vec<u32>> = Default::default();
        for task in self.table.tasks.values() {
            children.entry(task.parent()).or_default().push(task.pid);
        }
        while let Some(pid) = family.pop() {
            family.extend(children.remove(&pid).unwrap_or_default());
            if let Some(task) = self.table.tasks.get_mut(&pid) {
                task.tagged = true;
            }
        }
    }
    /// The processes that a command is for: the tagged ones, or the one under the bar.
    pub fn targets(&self) -> Vec<u32> {
        let tagged = self.table.tasks.values().filter(|t| t.tagged);
        let mut pids: Vec<u32> = tagged.map(|t| t.pid).collect();
        pids.sort_unstable();
        if pids.is_empty() {
            pids.extend(self.selected().map(|t| t.pid));
        }
        pids
    }
    /// Do something to each of them. The terminal says with its bell that one was refused.
    pub fn each<T>(&mut self, mut act: impl FnMut(&mut Self, u32) -> std::io::Result<T>) {
        let mut refused = false;
        for pid in self.targets() {
            refused |= act(self, pid).is_err();
        }
        if refused {
            self.bell();
        }
        // The next look shows what has come of it.
        self.next = self.next.min(Instant::now() + Duration::from_millis(200));
    }
    fn nice(&mut self, by: i32) {
        self.each(|app, pid| {
            let old = getpriority(Scope::Process, pid)?;
            setpriority(Scope::Process, pid, old + by)?;
            let new = getpriority(Scope::Process, pid)?;
            if let Some(task) = app.table.tasks.get_mut(&pid) {
                task.set_nice(new);
            }
            Ok(())
        });
    }
    /// The same for the group that the kernel made of a session, sched(7).
    fn group_nice(&mut self, by: i32) {
        self.each(|app, pid| {
            let gone = || std::io::Error::from(std::io::ErrorKind::NotFound);
            let (_, old) = app.proc.autogroup(pid).ok_or_else(gone)?;
            let new = (old + i128::from(by)).clamp(-20, 19);
            std::fs::write(app.proc.process(pid).join("autogroup"), new.to_string())
        });
    }

    /// A click in the list, on its titles, on a tab, or on a label of the last row.
    pub fn click(&mut self, row: usize, col: usize) -> Result<(), End> {
        if self.bar_shown() && row + 1 == self.grid.rows {
            let bar = self.finder.bar().map_or(&MAIN_BAR[..], |b| b.0);
            return match pressed(bar, col) {
                Some(key) => self.key(key),
                None => Ok(()),
            };
        }
        self.marked = self.finder.typing.take().is_some();
        let rect = self.list_rect(0);
        if row + 1 == rect.row && self.tabs_shown() {
            let mut start = 2;
            for n in 0..self.settings.screens.len() {
                let end = start + self.settings.screens[n].name.chars().count() + 2;
                if (start..end).contains(&col) {
                    self.show_screen(n);
                }
                start = end + 1;
            }
        } else if row == rect.row {
            self.click_title(self.place.left + col);
        } else if row > rect.row {
            let row = self.place.top + row - rect.row - 1;
            if row >= self.rows.len() {
                return Ok(());
            }
            if row == self.place.selected {
                self.turn(row);
            }
            (self.place.selected, self.following) = (row, None);
        }
        Ok(())
    }
    /// Sort by the column whose title is there, or turn its order round.
    fn click_title(&mut self, col: usize) {
        let view = self.view();
        let screen = self.settings.screen();
        let mut end = 0;
        let under = screen.columns.iter().copied().find(|&c| {
            end += view.title(c).chars().count();
            col < end
        });
        // The last column goes on to the edge.
        let Some(field) = under.or(screen.columns.last().copied()) else {
            return;
        };
        if field == screen.order().0 {
            self.settings.screen_mut().invert();
            self.arrange();
        } else {
            self.sort_by(field);
        }
    }
}

/// The letter of a command, which some keys have beside their own name.
fn command(key: &Key) -> Option<u8> {
    Some(match key {
        Key::Function(n @ 1..=10) => b"hS/\\t>][kq"[usize::from(*n) - 1],
        Key::Byte(b'?') => b'h',
        Key::Byte(b'C') => b'S',
        Key::Byte(b'<' | b'.' | b',') => b'>',
        Key::Byte(b) => *b,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_goes_round() {
        let lines = ["ab", "x", "AB c", "ab"];
        let mut finder = Finder::default();
        finder.start(Typing::Search);
        for b in *b"ab" {
            assert!(matches!(
                finder.key(&Key::Byte(b)),
                Change::Search(Step::First)
            ));
        }
        let mut find = |step, from| finder.find(step, from, 4, |n| Some(lines[n]));
        assert_eq!(find(Step::First, 3), Some(0));
        assert_eq!(find(Step::Next, 0), Some(2));
        assert_eq!(find(Step::Next, 3), Some(0));
        assert_eq!(find(Step::Back, 2), Some(0));
        assert_eq!(find(Step::Back, 0), Some(3));
    }

    #[test]
    fn a_label_stands_for_its_key() {
        assert_eq!(pressed(&MAIN_BAR, 0), Some(Key::Function(1)));
        assert_eq!(pressed(&MAIN_BAR, 80), Some(Key::Function(10)));
        assert_eq!(pressed(&MAIN_BAR, 81), None);
        assert_eq!(pressed(&FILTER_BAR, 12), Some(Key::Escape));
    }
}
