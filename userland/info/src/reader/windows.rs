//! Several windows on the screen, one above the other. The sizes that they get are those that
//! the reference gave them.
use super::Reader;
use crate::{
    keys::Command,
    view::{layout, Subject, View},
};

/// The fewest lines of text that a window has.
const LEAST: usize = 2;

/// A window that the cursor is not in.
pub(super) struct Window {
    pub view: View,
    history: Vec<View>,
    pub tall: usize,
    pub cut: bool,
}

impl Reader<'_> {
    pub(super) fn count(&self) -> usize {
        self.windows.len() + 1
    }

    /// Whether the window with a number is not the one with the cursor, and its place then.
    fn other(&self, n: usize) -> Option<usize> {
        (n != self.at).then(|| n - usize::from(n > self.at))
    }

    pub(super) fn window(&self, n: usize) -> (&View, usize, bool) {
        match self.other(n).map(|i| &self.windows[i]) {
            Some(window) => (&window.view, window.tall, window.cut),
            None => (&self.view, self.tall, self.cut),
        }
    }

    fn tall_of(&mut self, n: usize) -> &mut usize {
        match self.other(n) {
            Some(i) => &mut self.windows[i].tall,
            None => &mut self.tall,
        }
    }

    /// Have the cursor of each window in it.
    fn fit(&mut self) {
        for window in &mut self.windows {
            window.view.keep_point(window.tall);
        }
        self.show_cursor();
    }

    /// Put the cursor in the window with a number.
    pub(super) fn enter(&mut self, n: usize) {
        let Some(i) = self.other(n) else {
            return;
        };
        let mut window = self.windows.remove(i);
        std::mem::swap(&mut self.view, &mut window.view);
        std::mem::swap(&mut self.history, &mut window.history);
        std::mem::swap(&mut self.tall, &mut window.tall);
        std::mem::swap(&mut self.cut, &mut window.cut);
        let old = self.at - usize::from(n < self.at);
        self.windows.insert(old, window);
        self.at = n;
        self.last = None;
        self.column = None;
    }

    /// Go some windows on, around the ends.
    pub(super) fn go_on(&mut self, windows: i64) {
        let count = self.count();
        let step = windows.rem_euclid(count as i64) as usize;
        self.enter((self.at + step) % count);
    }

    /// A window below this one, with a number of lines.
    fn insert(&mut self, view: View, tall: usize) {
        self.tall -= tall + 1;
        let window = Window {
            view,
            history: Vec::new(),
            tall,
            cut: false,
        };
        self.windows.insert(self.at, window);
        self.fit();
        self.tile_if_wanted();
    }

    pub(super) fn split(&mut self) -> bool {
        let lower = (self.tall / 2).saturating_sub(1);
        if lower < LEAST {
            self.fail("Resulting window would be too small");
            return false;
        }
        let mut view = self.view.clone();
        view.point = view.rows[view.top].bytes.start;
        let cut = self.cut;
        self.insert(view, lower);
        self.windows[self.at].cut = cut;
        true
    }

    /// Close the window with a number. The next one gets its lines, or the one before.
    pub(super) fn close(&mut self, n: usize) {
        if self.windows.is_empty() {
            return;
        }
        let near = if n + 1 < self.count() { n + 1 } else { n - 1 };
        let lines = *self.tall_of(n) + 1;
        *self.tall_of(near) += lines;
        if n == self.at {
            self.enter(near);
        }
        let Some(i) = self.other(n) else {
            return;
        };
        self.windows.remove(i);
        self.at -= usize::from(n < self.at);
        self.fit();
        self.tile_if_wanted();
    }

    pub(super) fn close_others(&mut self) {
        self.windows.clear();
        self.at = 0;
        self.tall = self.room() - 1;
    }

    /// More lines for this window, or fewer. The next one gives them, or the one before.
    pub(super) fn grow(&mut self, lines: i64) {
        if self.windows.is_empty() {
            return;
        }
        let n = self.at;
        let near = if n + 1 < self.count() { n + 1 } else { n - 1 };
        let left = (*self.tall_of(near) as i64).saturating_sub(lines);
        let new = (self.tall as i64).saturating_add(lines);
        let least = LEAST as i64;
        if left > least && new >= least {
            *self.tall_of(near) = left as usize;
            self.tall = new as usize;
            self.fit();
        }
    }

    /// The lines that all windows share.
    fn room(&self) -> usize {
        self.size.0.saturating_sub(1).max(2)
    }

    pub(super) fn tile(&mut self) {
        let (count, room) = (self.count(), self.room());
        let each = room / count;
        if each > LEAST {
            for n in 0..count {
                *self.tall_of(n) = each - 1;
            }
            *self.tall_of(count - 1) += room - each * count;
            self.fit();
        }
    }

    fn tile_if_wanted(&mut self) {
        if self.settings.on("automatic-tiling") {
            self.tile();
        }
    }

    /// The window that a page of the reader is in.
    pub(super) fn titled(&self, title: &str) -> Option<usize> {
        (0..self.count()).find(
            |&n| matches!(&self.window(n).0.subject, Subject::Made { title: t, .. } if t == title),
        )
    }

    /// Show a page of the reader in a window of its own: the one that it has, a new one, or, with
    /// several, the next one.
    pub(super) fn aside(&mut self, title: &str, text: Vec<u8>) {
        let subject = Subject::Made {
            title: title.into(),
            text,
            manual: self.view.manual().cloned(),
        };
        if let Some(n) = self.titled(title) {
            self.enter(n);
            self.view = View::new(self.library, subject, self.size.1, self.cut);
            return;
        }
        let is_one = self.windows.is_empty();
        if is_one && !self.split() {
            // Here, then.
            self.message.clear();
            self.bell = false;
        }
        self.go_on(1);
        if is_one && self.count() > 1 {
            self.view = View::new(self.library, subject, self.size.1, self.cut);
        } else {
            self.show(subject, 0);
        }
    }

    /// A window for each subject, below this one if it `stays`. As many as there is room for.
    pub(super) fn open_all(&mut self, subjects: Vec<Subject>, stays: bool) {
        let most = (self.room() / (LEAST + 1)).max(1);
        let wanted = subjects.len() + usize::from(stays);
        if wanted > most {
            self.fail("There is no room for a window for each of them");
        }
        self.close_others();
        let mut subjects = subjects.into_iter().take(most - usize::from(stays));
        if !stays {
            if let Some(first) = subjects.next() {
                self.view = View::new(self.library, first, self.size.1, self.cut);
            }
        }
        for subject in subjects {
            let window = Window {
                view: View::new(self.library, subject, self.size.1, false),
                history: Vec::new(),
                tall: LEAST,
                cut: false,
            };
            self.windows.push(window);
        }
        self.tile();
        // The last one of a menu, and the one before the last of the nodes that --node names.
        let behind = if stays { 1 } else { 2 };
        self.enter(self.count().saturating_sub(behind));
    }

    /// Show the footnotes of this node in a window as large as they are, or close it.
    pub(super) fn footnotes(&mut self, notes: Option<Vec<u8>>) {
        let title = match self.view.manual() {
            Some(manual) => format!("({})*Footnotes*", manual.short_name()),
            None => "*Footnotes*".into(),
        };
        let ends = |n: &usize| self.window(*n).0.title().ends_with("*Footnotes*");
        if let Some(n) = (0..self.count()).find(ends) {
            self.close(n);
        }
        let Some(text) = notes else {
            return;
        };
        let subject = Subject::Made {
            title,
            text,
            manual: self.view.manual().cloned(),
        };
        let view = View::new(self.library, subject, self.size.1, false);
        let most = self.tall.saturating_sub(LEAST + 1);
        if most >= LEAST {
            let tall = view.rows.len().clamp(LEAST, most);
            self.insert(view, tall);
        }
    }

    /// Do a command in the window after this one.
    pub(super) fn in_other(&mut self, command: Command, count: Option<i64>) {
        let (at, last) = (self.at, self.last.take());
        self.go_on(1);
        match count {
            Some(count) => self.counted(command, count),
            None => self.once(command),
        }
        self.show_cursor();
        self.enter(at);
        self.last = last;
    }

    /// Lay the lines of all windows out again.
    pub(super) fn lay_out(&mut self) {
        let width = self.size.1;
        let again = |view: &mut View, tall: usize, cut: bool, step: usize| {
            let start = view.rows[view.top].bytes.start;
            view.rows = layout(&view.page.text, width, view.page.plain, cut);
            view.top = view.row(start);
            view.show_point(tall, step);
        };
        let step = self.settings.number("scroll-step");
        for window in &mut self.windows {
            for view in window.history.iter_mut().chain([&mut window.view]) {
                again(view, window.tall, window.cut, step);
            }
        }
        for view in self.history.iter_mut().chain([&mut self.view]) {
            again(view, self.tall, self.cut, step);
        }
    }

    /// Another size of the screen. This window gets new lines, and the largest one gives those
    /// that are gone. Windows that have no room are closed.
    pub(super) fn resize(&mut self, size: (usize, usize)) {
        self.size = size;
        let room = self.room();
        while self.count() * (LEAST + 1) > room && self.count() > 1 {
            let last = self.count() - 1;
            self.close(if last == self.at { last - 1 } else { last });
        }
        let used = self.windows.iter().map(|w| w.tall + 1).sum::<usize>() + self.tall + 1;
        self.tall += room.saturating_sub(used);
        for _ in room..used {
            let largest = (0..self.count()).max_by_key(|&n| self.window(n).1);
            *self.tall_of(largest.unwrap_or(self.at)) -= 1;
        }
        self.lay_out();
    }
}
