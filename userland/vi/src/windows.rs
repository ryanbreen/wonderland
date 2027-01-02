//! The windows of the screen: Vim's reference manual, windows.txt. The current window is in
//! the editor itself, and what the others have of their own waits here.
use crate::{
    again::Line,
    display::{one_row, Drawn, Painted, Ruler, PLAIN},
    edit::{Result, Visual},
    layout::{Layout, Place, Side, Split},
    motion::{Pos, Shape},
    operate::Block,
    paint::dressed,
    places::Where,
    popups::tinted,
    status::{asked_width, show, Key, Shown, Value},
};
use bu_bytes::{ByteSlice, Unit};
use bu_lines::colors::{Look, Match, Part};
use bu_lines::status::Mark;
use bu_lines::{Editor, Folder, Local, Size, Tags, Trail, WindowCommand};
use std::{collections::BTreeMap, io};

mod tabs;

pub(crate) use tabs::{Opening, NO_PAGE};

/// Vim's option winwidth: the current window is at least as wide.
const NO_ROOM: &str = "Not enough room";
const CHANGED: &str = "Other window contains changes";
const ALONE: &str = "Already only one window";

/// What a window has of its own.
#[derive(Clone, Default)]
pub(crate) struct Window {
    file: usize,
    line: Line,
    col: usize,
    top: Line,
    skip: usize,
    left: usize,
    scrolled: Option<(usize, usize)>,
    settled: Option<[usize; 9]>,
    filled: Option<(usize, usize)>,
    goal: Option<usize>,
    height: usize,
    cols: usize,
    aim: Aim,
    jumped: usize,
    change: Option<usize>,
    alternate: Option<usize>,
    left_at: BTreeMap<usize, usize>,
    options: Local,
    bound: Option<isize>,
    leads: bool,
    folder: Folder,
    matches: Vec<Match>,
    /// The number of its argument list, and which file of it this is.
    argument: (usize, usize),
    /// What its options were before its text was compared.
    before_comparing: Option<bu_lines::Before>,
}

impl Window {
    pub(crate) fn of_popup(file: usize, options: Local) -> Self {
        Self {
            file,
            options,
            line: Line { id: None, row: 1 },
            top: Line { id: None, row: 1 },
            height: 1,
            cols: 1,
            ..Self::default()
        }
    }
    pub(crate) fn options(&self) -> &Local {
        &self.options
    }
    pub(crate) fn file(&self) -> usize {
        self.file
    }
    pub(crate) fn compares(&self) -> bool {
        self.options.flag("diff").unwrap_or(false)
    }
    /// Its first line, and the cursor's line and column, as they were when it was left.
    pub(crate) fn place(&self) -> (usize, usize, usize) {
        (self.top.row.max(1), self.line.row.max(1), self.col)
    }
    pub(crate) fn arguments(&self) -> (usize, usize) {
        self.argument
    }
    pub(crate) fn folder(&self) -> &Folder {
        &self.folder
    }
    pub(crate) fn size(&self) -> (usize, usize) {
        (self.height, self.cols)
    }
}

/// How far down its window the cursor is, which the window keeps while its size changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Aim {
    /// A part of the window, as a fraction.
    pub part: (usize, usize),
    /// The size changed since, though not that of a window that was just made.
    pub resized: bool,
    made: bool,
    /// The cursor's row and column in the window when it was drawn.
    pub row: usize,
    pub col: usize,
}

/// The number of a window that is not there.
pub(crate) const NONE: usize = usize::MAX;

#[derive(Default)]
pub(crate) struct Windows {
    layout: Option<Layout>,
    pub current: usize,
    /// What the current window has selected while the windows are drawn: its text, the shape,
    /// the ends, and the block.
    pub selected: Option<(usize, Shape, (Pos, Pos), Option<Block>)>,
    /// Where the cursor was in the selection that a command line has ended.
    pub left: Pos,
    /// The first line that the current window showed when the cursor came to it.
    pub entered: usize,
    /// The windows were there from the start, which moves the keys of a command.
    pub early: bool,
    pub before: usize,
    pub made: usize,
    pages_made: usize,
    pub others: BTreeMap<usize, Window>,
    /// The pop-up windows, and the window below them while one of them is the current one.
    pub popups: BTreeMap<usize, Window>,
    pub under: Option<usize>,
    /// The tab pages, if there are more than one, and which of them is current.
    pages: Vec<tabs::Page>,
    pub page: usize,
    last_page: usize,
    /// The number of the only tab page, which it had in the list when there were others.
    alone: usize,
    /// A look at another window starts or ends, which gives none of them another size.
    pub quiet: bool,
    /// The window that the others were last bound to.
    leader: usize,
    /// Where the cursor was when the others were, and where Ctrl-E or Ctrl-Y left it.
    bound_at: Option<Pos>,
    pub rolled: Option<Pos>,
}

impl Windows {
    pub fn count(&self) -> usize {
        self.others.len() + 1 - usize::from(self.under.is_some())
    }

    pub fn are_many(&self) -> bool {
        self.count() > 1
    }
    /// Leave a window that was the current one.
    pub fn put(&mut self, id: usize, window: Window) {
        match self.under {
            Some(_) => self.popups.insert(id, window),
            None => self.others.insert(id, window),
        };
    }
    /// Take a window to be the current one instead of another, which was put away.
    pub fn take(&mut self, id: usize) -> Option<Window> {
        let old = std::mem::replace(&mut self.current, id);
        if let Some(window) = self.others.remove(&id) {
            self.under = None;
            return Some(window);
        }
        let window = self.popups.remove(&id);
        match window.is_some() {
            true => self.under = Some(self.under.unwrap_or(old)),
            false => self.current = old,
        }
        window
    }
    pub fn window(&self, id: usize) -> Option<&Window> {
        self.others.get(&id).or_else(|| self.popups.get(&id))
    }
}

impl Visual {
    /// What the current window has of its own.
    pub(crate) fn parked(&self) -> Window {
        Window {
            file: self.editor.number(),
            line: self.line_at(self.pos.row),
            col: self.pos.col,
            // Measured: the first line stays at the top when lines come above it.
            top: match self.top {
                1 => Line { id: None, row: 1 },
                top => self.line_at(top),
            },
            skip: self.skip,
            left: self.left,
            scrolled: self.scrolled,
            settled: self.settled,
            filled: self.filled,
            goal: self.goal,
            height: self.height,
            cols: self.cols,
            aim: self.aim,
            jumped: self.jumped,
            change: self.change,
            alternate: self.editor.alternate(),
            left_at: self.editor.left_at.clone(),
            options: self.editor.window_options(),
            bound: self.bound,
            leads: self.leads,
            folder: self.editor.folder.clone(),
            matches: self.editor.matches.clone(),
            argument: self.editor.argument_at(),
            before_comparing: self.editor.before_comparing.clone(),
        }
    }

    /// Take the place of a window whose file is here.
    pub(crate) fn take_place(&mut self, window: &Window) {
        self.editor.window_id = self.window_id();
        self.editor.set_window_options(&window.options);
        self.editor.folder.clone_from(&window.folder);
        self.editor.matches.clone_from(&window.matches);
        self.editor.set_alternate(window.alternate);
        self.editor.left_at = window.left_at.clone();
        self.editor.enter_arguments(window.argument);
        self.editor
            .before_comparing
            .clone_from(&window.before_comparing);
        self.top = self.find_line(window.top);
        self.pos = Pos::new(self.find_line(window.line), window.col);
        // Measured: a window that a selection was left in keeps the end of its line.
        self.pos = self.clamp(self.pos, true);
        self.skip = window.skip;
        self.left = window.left;
        self.scrolled = window.scrolled;
        self.settled = window.settled;
        self.filled = window.filled;
        self.goal = window.goal;
        self.height = window.height;
        self.cols = window.cols;
        self.aim = window.aim;
        self.jumped = window.jumped;
        self.bound = window.bound;
        self.leads = window.leads;
        self.change = window.change;
    }

    pub(crate) fn layout(&mut self) -> &mut Layout {
        let (rows, cols) = self.room();
        let current = self.windows.under.unwrap_or(self.windows.current);
        let layout = self.windows.layout.take();
        let layout = layout.filter(|_| self.windows.are_many());
        let mut layout = layout.unwrap_or_else(|| Layout::new(current, rows, cols));
        // The windows that keep their size among those that get equal ones.
        layout.set_fixed(|id| {
            let names = ["winfixheight", "winfixwidth"];
            match self.windows.others.get(&id) {
                Some(other) => names.map(|name| other.options.flag(name).unwrap_or(false)),
                None => names.map(|name| id == current && self.editor.flag(name)),
            }
        });
        self.windows.layout.insert(layout)
    }

    fn after(&self) -> [bool; 2] {
        [
            self.editor.flag("splitbelow"),
            self.editor.flag("splitright"),
        ]
    }

    /// Tell the editor which files the other windows show.
    pub(crate) fn tell_files(&mut self) {
        let others = self.windows.others.values().map(|window| window.file);
        let pages = self.windows.pages.iter().flat_map(tabs::Page::files);
        let popups = self.windows.popups.values().map(|window| window.file);
        self.editor.elsewhere = others.chain(pages).chain(popups).collect();
        let here = self.windows.others.keys().chain([&self.windows.current]);
        self.editor.windows_here = here.map(|id| id + crate::scripted::FIRST_WINDOW).collect();
        let windows = &self.windows;
        let there = |id: usize| {
            let id = id.saturating_sub(crate::scripted::FIRST_WINDOW);
            let paged = |page: &tabs::Page| page.has(id);
            id == windows.current || windows.window(id).is_some() || windows.pages.iter().any(paged)
        };
        self.editor.keep_folds(there);
        self.editor.keep_lists(there);
    }

    /// The rows and columns that the current window has at least.
    pub(crate) fn least(&self) -> [usize; 2] {
        ["winheight", "winwidth"].map(|name| self.editor.num(name))
    }
    /// Make the current window at least as large as it has to be.
    pub(crate) fn widen(&mut self) {
        let current = self.windows.current;
        let least = self.least();
        let layout = self.layout();
        for (across, least) in [false, true].into_iter().zip(least) {
            if layout.size(current, across) <= least {
                layout.resize(current, across, least);
            }
        }
    }

    /// The windows with one more at the place of the current one, and the rows or columns of
    /// its text, or no room.
    fn room_for(
        &mut self,
        across: bool,
        side: bu_lines::Side,
        size: Option<usize>,
    ) -> Result<(Layout, usize)> {
        let (old, new) = (self.windows.current, self.windows.made + 1);
        let after = match side {
            bu_lines::Side::Usual => self.after()[usize::from(across)],
            bu_lines::Side::Before | bu_lines::Side::First => false,
            _ => true,
        };
        let how = Split {
            across,
            after,
            size,
            equal: self.editor.flag("equalalways"),
            bar: usize::from(!across && self.has_bar(old)),
            least: self.least(),
        };
        let edge = matches!(side, bu_lines::Side::First | bu_lines::Side::Last);
        let (rows, cols) = self.room();
        let mut layout = self.layout().clone();
        if !layout.fit(rows, cols) {
            return Err(NO_ROOM);
        }
        let first = match edge {
            true => layout.split_edge(new, how),
            false => layout.split(old, new, how),
        };
        Ok((layout, first.ok_or(NO_ROOM)?))
    }

    /// Make a window at the place of the current one, and go to it.
    pub(crate) fn split(
        &mut self,
        across: bool,
        side: bu_lines::Side,
        size: Option<usize>,
    ) -> Result<()> {
        let old = self.windows.current;
        let new = self.windows.made + 1;
        if let bu_lines::Side::Page(after) = side {
            self.new_page(after);
            return Ok(());
        }
        let (layout, first) = self.room_for(across, side, size)?;
        let layout = self.windows.layout.insert(layout);
        let left = layout.size(old, false) - 1;
        let made = layout.size(new, false) - 1;
        let width = layout.size(new, true) - 1;
        // The old window has the cursor while it gets its size, so scrolloff counts there.
        let (alone, before) = (!self.windows.are_many(), self.parked());
        self.resized(left, self.cols);
        let top = self.top;
        self.follow(self.pos);
        if alone && self.top > top {
            // Measured: not below the cursor, where there was no other window.
            self.top = top;
        }
        self.aim.resized = alone || first != made;
        self.take_aim();
        let mut own = self.parked();
        self.take_place(&before);
        let first = if across { made } else { first };
        self.resized(first, self.cols);
        if across {
            // Measured: a line that is folded now moves the text in both windows alike.
            self.cols = width;
            self.follow(self.pos);
            self.aim.resized = false;
            self.take_aim();
            let place = self.parked();
            (own.top, own.skip, own.aim) = (place.top, place.skip, place.aim);
        }
        if first == made {
            self.aim.part = (0, 0);
        } else if self.aim.row != before.aim.row {
            self.aim.part = (2 * self.aim.row + 1, 2 * first);
        }
        self.aim.made = true;
        self.copy_trail(old);
        self.windows.others.insert(old, own);
        self.windows.made = new;
        self.windows.before = old;
        self.windows.current = new;
        self.editor.loosen_window();
        self.editor.before_comparing = None;
        self.editor.window_id = self.window_id();
        self.lowered = None;
        self.windows.entered = self.top;
        if size.is_none() {
            self.widen();
        }
        self.tell_files();
        Ok(())
    }

    /// Go to another window of this page, and leave the current one as it is.
    pub(crate) fn enter(&mut self, id: usize, out: &mut dyn io::Write) -> Result<()> {
        let Some(window) = self.windows.window(id) else {
            return Ok(());
        };
        self.leave_window(window.file != self.editor.number(), false, false, out);
        // Those commands can have closed it, or gone there.
        let Some(window) = self.windows.window(id) else {
            return Ok(());
        };
        let other = window.file != self.editor.number();
        self.switch(id, Leave::Open, out)?;
        self.enter_window(other, false, out);
        Ok(())
    }
    /// Go to a window by its number, on whichever page it is. Returns whether it is the current
    /// one then.
    pub(crate) fn go_to_window(&mut self, id: usize, out: &mut dyn io::Write) -> Result<bool> {
        match self.windows.page_of(id) {
            None => return Ok(false),
            Some(page) if page != self.windows.page_id() => {
                self.go_to_page(page, Leave::Open, out)?;
            }
            Some(_) => {}
        }
        self.enter(id, out)?;
        Ok(self.windows.current == id)
    }
    /// Make another window of this page the current one, before any commands of events run.
    pub(crate) fn switch(
        &mut self,
        id: usize,
        leave: Leave,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        if self.windows.window(id).is_none() {
            return Ok(());
        }
        let old = self.windows.current;
        let (own, trail) = self.leave_for(id);
        let (force, hide) = match leave {
            Leave::Open => {
                self.editor.trails.insert(old, trail);
                self.windows.put(old, own);
                (false, false)
            }
            Leave::Closed { force, hide } => (force, hide),
        };
        self.windows.before = old;
        let next = self.windows.take(id).unwrap_or_default();
        self.arrive_in(&next, force, hide, out)
    }

    /// Run the commands for the window that is left, and for its file, if the next window has
    /// another one. At the start no window is left. Returns whether the window has unsaved text
    /// after them that nobody was asked about.
    pub(super) fn leave_window(
        &mut self,
        other: bool,
        page: bool,
        closes: bool,
        out: &mut dyn io::Write,
    ) -> bool {
        if self.editor.first {
            return false;
        }
        let (number, saved) = (self.editor.number(), !self.editor.buffer.modified());
        if other {
            self.fire("BufLeave", out);
        }
        self.fire("WinLeave", out);
        if page {
            self.fire("TabLeave", out);
        }
        if closes {
            self.tell_window("WinClosed", self.windows.current, self.editor.number(), out);
        }
        if closes && !self.editor.elsewhere.contains(&self.editor.number()) {
            self.fire("BufWinLeave", out);
        }
        self.editor.is_new_loss(number, saved)
    }
    /// The same for the window that is entered.
    pub(super) fn enter_window(&mut self, other: bool, page: bool, out: &mut dyn io::Write) {
        self.fire("WinEnter", out);
        if page {
            self.fire("TabEnter", out);
        }
        if other {
            self.fire("BufEnter", out);
        }
    }
    /// Run the commands of an event about a window.
    pub(super) fn tell_window(
        &mut self,
        event: &'static str,
        id: usize,
        file: usize,
        out: &mut dyn io::Write,
    ) {
        if self.editor.awaits(event) && !self.editor.first {
            let id = crate::scripted::FIRST_WINDOW + id;
            let result = self.run_unseen(|editor| editor.run_window(event, (id, file), out));
            if let Err(error) = result.or_else(|error| self.editor.keep_thrown(error)) {
                self.fail(error);
            }
        }
    }
    /// The same for one that has nothing to tell yet.
    pub(super) fn tell_blank(&mut self, event: &'static str, out: &mut dyn io::Write) {
        if self.editor.awaits(event) && !self.editor.first {
            let result = self.run_unseen(|editor| editor.run_blank(event, out));
            if let Err(error) = result.or_else(|error| self.editor.keep_thrown(error)) {
                self.fail(error);
            }
        }
    }
    /// Make a window as a command does, which runs commands of events too.
    fn split_off(
        &mut self,
        across: bool,
        side: bu_lines::Side,
        size: Option<usize>,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        // Without room the cursor stays in its window, and no event comes.
        let page = matches!(side, bu_lines::Side::Page(_));
        if !page {
            self.room_for(across, side, size)?;
            self.tell_blank("WinNewPre", out);
        }
        self.leave_window(false, page, false, out);
        self.split(across, side, size)?;
        let made = self.window_id();
        if !self.editor.first {
            self.fire("WinNew", out);
            self.fire("WinEnter", out);
            if page {
                self.fire("TabNew", out);
                self.fire("TabEnter", out);
            }
        }
        self.editor.split = made;
        Ok(())
    }

    /// Take what the current window has of its own, and give the editor the ways back of the
    /// one that is entered next. Returns those of the current one too.
    fn leave_for(&mut self, next: usize) -> (Window, Trail) {
        self.unselect();
        self.locate();
        let own = self.parked();
        let (jumps, tags) = self.editor.trails.remove(&next).unwrap_or_default();
        let jumps = std::mem::replace(&mut self.editor.jumps, jumps);
        let tags = std::mem::replace(&mut self.editor.tag_stack, tags);
        (own, (jumps, tags))
    }

    /// Give a window the ways back that the current one keeps too.
    fn copy_trail(&mut self, to: usize) {
        let trail = (self.editor.jumps.clone(), self.editor.tag_stack.clone());
        self.editor.trails.insert(to, trail);
        let made = crate::scripted::FIRST_WINDOW + self.windows.made + 1;
        self.editor.share_folds(made);
        self.editor.share_lists(made);
    }

    /// Show the text of the window that is current now.
    fn arrive_in(
        &mut self,
        next: &Window,
        force: bool,
        hide: bool,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        self.tell_files();
        if next.file != self.editor.number() {
            self.editor.show(next.file, force, hide, out)?;
            self.start_text();
        }
        // The place before the latest jump is one of the window.
        let last = self.editor.count_jumps().checked_sub(1);
        let (file, row, col) = last.and_then(|at| self.editor.jump(at)).unwrap_or_default();
        if file == self.editor.number() {
            let _ = self.editor.buffer.mark(b'\'', row, col);
        }
        self.take_place(next);
        self.editor.settle_folder();
        if self.windows.quiet {
            self.locate();
            return Ok(());
        }
        // Where Ctrl-F or Ctrl-E left the text counts only while the cursor stays there.
        (self.scrolled, self.settled) = (None, None);
        (self.aim.row, self.aim.resized) = (self.cursor_cell().0, false);
        self.windows.entered = self.top;
        self.locate();
        self.widen();
        Ok(())
    }

    fn close(&mut self, force: bool, hide: bool, out: &mut dyn io::Write) -> Result<bool> {
        if !self.windows.are_many() {
            let many = !self.windows.pages.is_empty();
            if many {
                self.close_page(self.windows.page_id(), force, hide, out)?;
            }
            return Ok(many);
        }
        let id = self.windows.current;
        let compares = self.editor.flag("diff");
        let other = |vi: &Self, next| {
            let next = vi.windows.others.get(&next);
            next.is_some_and(|window| window.file != vi.editor.number())
        };
        // The commands of the events see the window, and can close it themselves.
        let (after, equal, least) = (self.after(), self.editor.flag("equalalways"), self.least());
        let next = self.layout().clone().close(id, after, equal, least);
        let enters = next.is_some_and(|next| other(self, next));
        let unasked = self.leave_window(enters, false, true, out);
        if self.windows.current != id {
            if let Some(window) = self.windows.others.get(&id) {
                let file = window.file;
                self.close_other(id);
                self.editor.release(file, false);
            }
            return Ok(true);
        }
        // It stays if they left it alone.
        let next = match self.windows.are_many() {
            true => self.layout().close(id, after, equal, least),
            false => None,
        };
        if let Some(next) = next {
            let other = other(self, next);
            let hide = hide || unasked;
            self.switch(next, Leave::Closed { force, hide }, out)?;
            // The window before this one is gone.
            self.windows.before = self.windows.current;
            if compares {
                // Measured: the lines are still folded as before when the window gets its size.
                self.fit();
                self.end_comparison();
            }
            self.enter_window(other, false, out);
        }
        Ok(true)
    }

    /// Close another window than the current one.
    fn close_other(&mut self, id: usize) {
        let after = self.after();
        let equal = self.editor.flag("equalalways");
        let current = self.windows.current;
        let least = self.least();
        let layout = self.layout();
        let across = layout.is_across(id);
        layout.close(id, after, false, least);
        if equal {
            layout.equalize(current, Some(across), least);
        }
        let closed = self.windows.others.remove(&id);
        self.editor.trails.remove(&id);
        self.tell_files();
        let shown = |window: &Window| self.editor.elsewhere.contains(&window.file);
        let compares = closed.as_ref().is_some_and(Window::compares);
        let gone = closed.as_ref().filter(|window| !shown(window));
        let gone = gone.map(|window| (window.file, window.options.clone()));
        if let Some(window) = closed.filter(shown) {
            // Measured: :ls knows the line of a file that another window still shows.
            let row = window.line.row;
            self.editor.left_at.entry(window.file).or_insert(row);
        }
        if let Some((file, options)) = gone {
            let id = id + crate::scripted::FIRST_WINDOW;
            self.editor.leave_options(file, id, &options);
        }
        if compares {
            self.fit();
            self.end_comparison();
        }
    }

    /// Whether another window than one of them shows a file.
    fn is_shown_twice(&self, file: usize) -> bool {
        self.editor.elsewhere.iter().filter(|&&n| n == file).count() > 1
            || file == self.editor.number()
    }
    /// Whether a file has text that is not saved, and that nothing keeps without the window.
    fn would_lose(&self, file: usize) -> bool {
        !self.is_shown_twice(file) && !self.editor.hides(file) && self.editor.is_unsaved(file)
    }

    /// Close all other windows, except those whose text would be lost.
    fn only(&mut self, force: bool, out: &mut dyn io::Write) -> Result<()> {
        if !self.windows.are_many() {
            self.say(ALONE);
            return Ok(());
        }
        let mut result = Ok(());
        for id in self.layout().ids() {
            let Some(window) = self.windows.others.get(&id) else {
                continue;
            };
            match self.shut(id, window.file, (force, false), out) {
                Err(error) if error == CHANGED => result = Err(error),
                other => other?,
            }
        }
        result
    }
    /// Close another window of this page that shows a file, unless its text would be lost.
    fn shut(
        &mut self,
        id: usize,
        file: usize,
        (force, hide): (bool, bool),
        out: &mut dyn io::Write,
    ) -> Result<()> {
        let force = force || hide;
        if !force && self.would_lose(file) {
            return Err(CHANGED);
        }
        self.tell_window("WinClosed", id, file, out);
        if !self.is_shown_twice(file) && self.editor.awaits("BufWinLeave") {
            let name = self.editor.name_of(file).unwrap_or_default().to_vec();
            self.run_unseen(|editor| editor.fire_of("BufWinLeave", &name, file, out))?;
        }
        // The commands can have closed the window, or gone there, or left text in it that is
        // not saved.
        let still = self.windows.others.get(&id);
        if still.is_none_or(|window| window.file != file) {
            return Ok(());
        }
        if !force && self.would_lose(file) {
            return Err(CHANGED);
        }
        self.close_other(id);
        self.editor.release(file, hide);
        if !self.windows.others.contains_key(&self.windows.before) {
            self.windows.before = NONE;
        }
        Ok(())
    }

    /// What a command of the command line wants of the windows. Returns whether there was a
    /// window that it could be done with.
    fn window_command(&mut self, command: WindowCommand, out: &mut dyn io::Write) -> Result<bool> {
        if self.windows.under.is_some() {
            use WindowCommand::{
                Close, Enter, Find, Forget, Go, Join, Keep, Key, Only, Resize, Shut, Split,
            };
            match command {
                Only { .. } | Resize { .. } => return Ok(true),
                Close { .. }
                | Shut { .. }
                | Enter(_)
                | Find { .. }
                | Forget(_)
                | Go(_)
                | Join { .. }
                | Keep(_)
                | Key { .. }
                | Split { .. }
                | WindowCommand::Line { .. } => {
                    return Err(bu_lines::IN_POPUP);
                }
                WindowCommand::Tab(ref tab) if !matches!(tab, bu_lines::TabCommand::List) => {
                    return Err(bu_lines::IN_POPUP);
                }
                _ => {}
            }
        }
        match command {
            WindowCommand::Describe | WindowCommand::Nest | WindowCommand::Options(_) => {}
            WindowCommand::Pop(file) => self.make_popup(file),
            WindowCommand::Unpop(id) => self.drop_popup(id),
            WindowCommand::Fill { popup, file } => self.fill_popup(popup, file),
            WindowCommand::Enter(id) => {
                return self.go_to_window(id.saturating_sub(crate::scripted::FIRST_WINDOW), out);
            }
            WindowCommand::Visit(id) => {
                return self.visit(id.saturating_sub(crate::scripted::FIRST_WINDOW), out);
            }
            WindowCommand::Return => return self.end_visit(out),
            WindowCommand::Trails | WindowCommand::Indentation(_) | WindowCommand::Compare => {}
            WindowCommand::Cells { .. }
            | WindowCommand::Screen(_)
            | WindowCommand::ScreenLook { .. }
            | WindowCommand::Pointer => {}
            WindowCommand::Redraw => {}
            WindowCommand::Bind => self.binds = true,
            WindowCommand::Histories => self.prompt.lend(&mut self.editor.histories),
            WindowCommand::Declaration { name, local } => {
                let start = self.pos;
                let (found, _) = self.declared(&name, local, false)?;
                if found == start {
                    return Ok(false);
                }
                self.set_place(found);
                self.pos = found;
            }
            WindowCommand::ListPlaces { changes } => match changes {
                true => self.list_changes(out)?,
                false => self.list_jumps(out)?,
            },
            WindowCommand::Pull { window, across, by } => {
                let id = window.saturating_sub(crate::scripted::FIRST_WINDOW);
                self.layout().pull(id, across, by);
                self.fit();
            }
            WindowCommand::Join {
                window,
                to,
                across,
                after,
                size,
            } => {
                let id = |own: usize| own.saturating_sub(crate::scripted::FIRST_WINDOW);
                let how = Split {
                    across,
                    after,
                    size,
                    equal: self.editor.flag("equalalways"),
                    bar: 0,
                    least: self.least(),
                };
                let sides = self.after();
                let (window, to) = (id(window), id(to));
                let mut layout = self.layout().clone();
                let ids = layout.ids();
                if window == to || !ids.contains(&window) || !ids.contains(&to) {
                    return Ok(false);
                }
                layout.close(window, sides, how.equal, how.least);
                if layout.split(to, window, how).is_none() {
                    return Err(NO_ROOM);
                }
                self.windows.layout = Some(layout);
                self.fit();
            }
            WindowCommand::Split { across, side, size } => {
                self.split_off(across, side, size, out)?;
            }
            WindowCommand::Close { force, hide } => return self.close(force, hide, out),
            WindowCommand::Only { force } => self.only(force, out)?,
            WindowCommand::Shut { id, force, hide } => {
                let id = id.saturating_sub(crate::scripted::FIRST_WINDOW);
                match self.windows.others.get(&id).map(|window| window.file) {
                    Some(file) => {
                        self.shut(id, file, (force, hide), out)
                            .map_err(|error| match error {
                                CHANGED => bu_lines::MODIFIED,
                                error => error,
                            })?
                    }
                    None => return Ok(false),
                }
            }
            WindowCommand::Tab(command) => return self.tab_command(command, out),
            WindowCommand::Forget(file) => {
                self.forget_on_pages(file);
                let shows = |(id, window): (&usize, &Window)| (window.file == file).then_some(*id);
                let ids: Vec<_> = self.windows.others.iter().filter_map(shows).collect();
                let all = ids.len() == self.windows.others.len();
                if self.editor.number() == file && !all {
                    ids.into_iter().for_each(|id| self.close_other(id));
                    self.close(true, false, out)?;
                } else {
                    ids.into_iter().for_each(|id| self.close_other(id));
                    if self.editor.number() == file && !self.windows.pages.is_empty() {
                        self.close_page(self.windows.page_id(), true, false, out)?;
                    }
                }
            }
            WindowCommand::Before(id) => {
                let id = id.saturating_sub(crate::scripted::FIRST_WINDOW);
                if self.windows.others.contains_key(&id) {
                    self.windows.before = id;
                }
            }
            WindowCommand::Alternate(file) => {
                let before = self.windows.others.get_mut(&self.windows.before);
                if let Some(window) = before.filter(|window| window.file != file) {
                    window.alternate = Some(file);
                }
            }
            WindowCommand::Resize {
                across,
                size,
                window,
            } => {
                let ids = self.layout().ids();
                let window = window.map(|n| ids[n.clamp(1, ids.len()) - 1]);
                self.resize(window.unwrap_or(self.windows.current), across, size);
            }
            WindowCommand::Key { key, count } => self.do_window_key(key, count, out)?,
            WindowCommand::History {
                searches,
                first,
                last,
            } => {
                self.prompt.forget(self.editor.num("history"));
                let cols = self.editor.cols.unwrap_or(80);
                let text = self.prompt.show_history(searches, first, last, cols);
                self.editor.table = true;
                out.write_all(&text).map_err(|_| bu_lines::WRITE)?;
            }
            WindowCommand::Shows(file) => {
                let others = &self.windows.others;
                return Ok(others.values().any(|window| window.file == file));
            }
            WindowCommand::Keep(files) => return self.keep_windows(&files, out),
            WindowCommand::Line { files, across, top } => {
                self.line_windows(&files, across, top, out)?;
            }
            WindowCommand::Go(number) => {
                let ids = self.layout().ids();
                let Some(&id) = number.checked_sub(1).and_then(|at| ids.get(at)) else {
                    return Ok(false);
                };
                self.enter(id, out)?;
            }
            WindowCommand::Find { file, pages } => {
                let ids = self.layout().ids();
                let shows = |id: &usize| {
                    let window = self.windows.others.get(id);
                    window.is_some_and(|window| window.file == file)
                };
                let there = self.find_on_pages(file).filter(|_| pages);
                match ids.into_iter().find(shows).or(there) {
                    Some(id) => drop(self.go_to_window(id, out)?),
                    None => return Ok(false),
                }
            }
        }
        Ok(true)
    }

    /// The windows of the page in their order, with their files.
    fn shown_files(&mut self) -> Vec<(usize, usize)> {
        let own = self.editor.number();
        let ids = self.layout().ids().into_iter();
        ids.map(|id| {
            let window = self.windows.others.get(&id);
            (id, window.map_or(own, |window| window.file))
        })
        .collect()
    }

    fn keep_windows(&mut self, files: &[usize], out: &mut dyn io::Write) -> Result<bool> {
        let (mut seen, mut kept, mut closing) = (Vec::new(), Vec::new(), Vec::new());
        for (id, file) in self.shown_files() {
            let shown = self.editor.elsewhere.iter().filter(|&&n| n == file).count();
            let twice = shown > usize::from(file != self.editor.number());
            let lost = !twice && self.editor.is_unsaved(file) && !self.editor.hides(file);
            if lost || files.contains(&file) && !seen.contains(&file) {
                seen.push(file);
                kept.push(id);
            } else {
                closing.push((id, file));
            }
        }
        let stays = kept.contains(&self.windows.current);
        if let Some(&first) = kept.first().filter(|_| !stays) {
            self.enter(first, out)?;
        }
        for (id, file) in closing {
            // The commands of the events can have closed it, or changed its text.
            let still = self.windows.others.get(&id);
            if still.is_some_and(|window| window.file == file) && !self.would_lose(file) {
                self.close_other(id);
                self.editor.release(file, false);
            }
        }
        Ok(!kept.is_empty())
    }

    fn line_windows(
        &mut self,
        files: &[usize],
        across: bool,
        top: bool,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        let mut windows = self.shown_files();
        let place = |file| files.iter().position(|&n| n == file);
        windows.sort_by_key(|&(_, file)| place(file).map_or(0, |at| at + 1));
        let wanted = windows
            .iter()
            .find(|window| top || files.first() == Some(&window.1));
        let to = wanted.map_or(self.windows.current, |window| window.0);
        if windows.len() > 1 {
            let (rows, cols) = self.room();
            let ids: Vec<_> = windows.iter().map(|window| window.0).collect();
            let least = self.least();
            let mut layout = Layout::line(&ids, across, rows, cols);
            // Measured: the window that was made last has the row that is left over.
            layout.equalize(self.windows.current, None, least);
            self.windows.layout = Some(layout);
        }
        self.enter(to, out)
    }

    fn resize(&mut self, id: usize, across: bool, size: Size) {
        let bar = usize::from(!across && self.has_bar(id));
        let own = match !across && id == self.windows.current {
            true => self.height,
            false => self.layout().size(id, across).saturating_sub(1 + bar),
        };
        let size = match size {
            Size::Most => usize::MAX / 4,
            // Measured: a window with menus keeps a row of its text.
            Size::Exactly(size) => size.max(bar).saturating_add(bar),
            Size::More(by) => own.saturating_add_signed(by).saturating_add(bar),
        };
        if self.windows.are_many() {
            let whole = self.layout().whole_height();
            if !across && self.layout().size(id, false) == whole {
                // Measured: the last line takes the rows of a window that is as high as all, and
                // gives them back.
                let most = whole - 1 + self.message_rows() - 1;
                let size = size.clamp(1, most.max(1));
                self.editor.set_message_rows(most + 1 - size);
                self.fit();
                return;
            }
            self.layout().resize(id, across, size);
        } else if !across {
            if self.editor.num("laststatus") == 2 {
                // Measured: the last line takes the rows that a window with a status line loses.
                let whole = self.height + self.message_rows();
                let size = size.clamp(1, (whole - 1).max(1));
                if size != self.height {
                    self.editor.set_message_rows(whole - size);
                    self.fit();
                    self.unsay();
                }
                return;
            }
            if size < self.height {
                self.unsay();
            }
            // The rows below a window that is alone stay empty.
            self.lowered = Some(size.max(1));
        }
    }

    /// Give the window some rows, as z does with a number.
    pub(crate) fn lower(&mut self, size: usize) {
        if self.windows.are_many() {
            self.resize(self.windows.current, false, Size::Exactly(size));
        } else {
            self.lowered = Some(size);
            self.follow(self.pos);
            self.take_aim();
            self.resized(size.min(self.height.max(1)), self.cols);
        }
    }

    /// The commands after Ctrl-W.
    pub(crate) fn window_key(
        &mut self,
        key: u8,
        count: Option<usize>,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        self.follow(self.pos);
        self.take_aim();
        let result = self.do_window_key(key, count, out);
        self.fit();
        result
    }

    fn do_window_key(
        &mut self,
        key: u8,
        count: Option<usize>,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        if !matches!(key, b'q' | b'c' | 3 | 17) {
            self.editor.can_leave()?;
        }
        let n = count.unwrap_or(1).max(1);
        let current = self.windows.current;
        if key == b'T' {
            return self.window_to_page(count, out);
        }
        let ids = self.layout().ids();
        let at = ids.iter().position(|&id| id == current).unwrap_or(0);
        match key {
            b']' | 29 => return self.tag_key(Tags::Go, n, bu_lines::Shows::Window, out),
            b'}' => return self.preview_key(Tags::Go, count.unwrap_or(0), out),
            b'i' | 9 | b'd' | 4 => {
                let keys = (crate::edit::WINDOW, key);
                return self.include_key(keys, count.unwrap_or(0), out).map(drop);
            }
            b'f' | 6 | b'F' => return self.open_named(Where::Window, key == b'F', n, out),
            _ => {}
        }
        if key == 13 && self.editor.is_list() {
            return self.enter_entry(true, out);
        }
        // The other keys with Ctrl do the same as without it.
        let key = match key {
            8 => b'h',
            1..=26 => key | 0x60,
            30 => b'^',
            31 => b'_',
            _ => key,
        };
        let numbered = |name: &str| match count {
            Some(count) => format!("{count}{name}"),
            None => name.to_owned(),
        };
        match key {
            b's' | b'S' => self.split_off(false, bu_lines::Side::Usual, count, out)?,
            b'v' => self.split_off(true, bu_lines::Side::Usual, count, out)?,
            b'n' => return self.run_quietly(numbered("new").as_bytes(), out),
            b'^' if count.is_none() && self.editor.alternate().is_none() => {
                return Err("No alternate filename");
            }
            b'^' => {
                let name = count.map_or(String::new(), |count| count.to_string());
                return self.run_quietly(format!("split #{name}").as_bytes(), out);
            }
            b'q' => return self.run_quietly(b"quit", out),
            b'c' => return self.run_quietly(b"close", out),
            b'z' => return self.run_quietly(b"pclose", out),
            b'P' => return self.run_unseen(|editor| editor.go_to_preview(out)),
            b'o' => self.only(false, out)?,
            b'w' | b'W' => {
                let to = match (count, key) {
                    (Some(count), _) => count.clamp(1, ids.len()) - 1,
                    (None, b'w') => (at + 1) % ids.len(),
                    _ => (at + ids.len() - 1) % ids.len(),
                };
                self.enter(ids[to], out)?;
            }
            b't' => self.enter(ids[0], out)?,
            b'b' => self.enter(ids[ids.len() - 1], out)?,
            b'p' => self.enter(self.windows.before, out)?,
            b'h' | b'j' | b'k' | b'l' => {
                let side = side(key);
                let mut to = current;
                let mut place = (self.aim.row, self.aim.col);
                for _ in 0..n {
                    let Some(next) = self.layout().neighbor(to, side, place) else {
                        break;
                    };
                    to = next;
                    place = self
                        .windows
                        .others
                        .get(&to)
                        .map_or(place, |window| (window.aim.row, window.aim.col));
                }
                self.enter(to, out)?;
            }
            b'+' => self.resize(self.windows.current, false, Size::More(n as isize)),
            b'-' => self.resize(self.windows.current, false, Size::More(-(n as isize))),
            b'>' => self.resize(self.windows.current, true, Size::More(n as isize)),
            b'<' => self.resize(self.windows.current, true, Size::More(-(n as isize))),
            b'_' => self.resize(
                self.windows.current,
                false,
                count.map_or(Size::Most, Size::Exactly),
            ),
            b'|' => self.resize(
                self.windows.current,
                true,
                count.map_or(Size::Most, Size::Exactly),
            ),
            b'=' => {
                let least = self.least();
                self.layout().equalize(current, None, least);
            }
            b'x' => {
                if let Some(other) = self.layout().exchange(current, count) {
                    self.enter(other, out)?;
                }
            }
            b'r' | b'R' => {
                if !self.layout().rotate(current, key == b'R') && self.windows.are_many() {
                    return Err("Cannot rotate when another window is split");
                }
            }
            b'H' | b'J' | b'K' | b'L' => {
                let equal = self.editor.flag("equalalways");
                let after = self.after();
                let side = side(key.to_ascii_lowercase());
                let least = self.least();
                let layout = self.layout();
                if !layout.shift(current, side, equal, least, after) {
                    return Err(NO_ROOM);
                }
                self.widen();
            }
            _ => return Err(crate::edit::NOT_HERE),
        }
        Ok(())
    }

    /// Go to the entry of a list in the line of the cursor.
    pub(crate) fn enter_entry(&mut self, split: bool, out: &mut dyn io::Write) -> Result<()> {
        self.reset();
        self.unselect();
        self.run_unseen(|editor| editor.enter_entry(split, out).map(drop))
    }
    /// Run a command line that nobody typed, and which the message line does not show.
    pub(crate) fn run_quietly(&mut self, line: &[u8], out: &mut dyn io::Write) -> Result<()> {
        self.run_unseen(|editor| editor.command(line, &mut io::empty(), out))
    }
    pub(crate) fn run_unseen(&mut self, run: impl FnOnce(&mut Editor) -> Result<()>) -> Result<()> {
        self.locate();
        let old = (self.editor.buffer.current(), self.editor.buffer.revision());
        let result = self.run_command(run);
        let note = self.editor.take_note();
        if result.is_ok() && !note.is_empty() {
            self.tell(note);
        }
        self.arrive(old);
        result
    }

    /// Tell the editor which window has the cursor, for the numbers before :windo.
    pub(crate) fn number_window(&mut self) {
        let current = self.windows.current;
        let at = self.layout().ids().iter().position(|&id| id == current);
        self.editor.window = at.map_or(1, |at| at + 1);
        self.editor.window_id = self.window_id();
        self.number_page();
    }

    /// Bring the comparison of the texts of this page up to date.
    pub(crate) fn compare_windows(&mut self) -> bool {
        self.editor.page_id = self.windows.page_id();
        let others = self.windows.others.values();
        let mut all: Vec<_> = others
            .map(|window| (window.file, window.compares()))
            .collect();
        all.insert(0, (self.editor.number(), self.editor.flag("diff")));
        self.editor.compare_texts(&all)
    }

    /// Do what a command wants while the editor runs it.
    pub(crate) fn serve(
        &mut self,
        editor: &mut Editor,
        command: WindowCommand,
        out: &mut dyn io::Write,
    ) -> Result<bool> {
        std::mem::swap(&mut self.editor, editor);
        let (place, arrives) = (self.pos, std::mem::take(&mut self.editor.loaded));
        if arrives {
            self.start_text();
        }
        let row = self.editor.buffer.current().max(1);
        self.pos = self.clamp(Pos::new(row, self.editor.cursor), self.may_pass());
        self.restore_view();
        let returns = matches!(command, WindowCommand::Return);
        let asks = match command {
            WindowCommand::Describe => {
                self.editor.shapes = self.describe();
                self.describe_popups();
                true
            }
            WindowCommand::Compare => {
                self.compare_windows();
                true
            }
            WindowCommand::Nest => {
                self.editor.nests = self.nests();
                true
            }
            WindowCommand::Trails => {
                self.jumped = self.editor.settle_jumps(self.jumped);
                let changes = self.editor.buffer.changes.len();
                let back = changes - self.change.unwrap_or(changes).min(changes);
                self.editor.trail_back = [self.jumped, back];
                true
            }
            WindowCommand::Histories => {
                self.prompt.lend(&mut self.editor.histories);
                true
            }
            WindowCommand::Cells { window, row, col } => {
                let id = window.saturating_sub(crate::scripted::FIRST_WINDOW);
                let place = self.places().into_iter().find(|place| place.id == id);
                let cells = place.and_then(|place| {
                    let at = Pos::new(row, col);
                    self.in_window_of(&place, |vi| vi.cells_of(at, place.height))
                });
                self.editor.cells = cells.map_or(Vec::new(), Vec::from);
                true
            }
            WindowCommand::Pointer => {
                self.editor.cells = self.pointed();
                true
            }
            WindowCommand::Options(id) => {
                let id = id.saturating_sub(crate::scripted::FIRST_WINDOW);
                let paged = self.windows.pages.iter().find_map(|page| page.window(id));
                let window = self.windows.window(id).or(paged);
                self.editor.options_there = window.map(|window| window.options.clone());
                true
            }
            WindowCommand::Redraw => {
                let (rows, cols) = self.screen;
                if self.editor.listens() {
                    self.tell_all(bu_lines::Editor::tell_listeners, out);
                }
                if rows > 0 && self.pager.is_none() {
                    let message = self.message.clone();
                    let (lines, row, col) = self.frame(rows, cols);
                    self.message = message;
                    if let Some(asker) = self.editor.asker.clone() {
                        asker.draw(lines, (row, col));
                    }
                }
                true
            }
            WindowCommand::Screen(row) => {
                let mut lines = self.drawn.iter().chain(&self.drawn_below);
                let line = lines.nth(row).map(|line| crate::display::bare(line));
                self.editor.screen_row = line.unwrap_or_default();
                true
            }
            WindowCommand::ScreenLook { row, col } => {
                let mut lines = self.drawn.iter().chain(&self.drawn_below);
                let look = lines
                    .nth(row)
                    .map(|line| crate::display::look_at(line, col));
                self.editor.cells = vec![look.unwrap_or(0)];
                true
            }
            WindowCommand::Indentation(row) => {
                self.editor.indentation = self.code_indent(row);
                true
            }
            _ => false,
        };
        if asks {
            std::mem::swap(&mut self.editor, editor);
            if !arrives {
                self.pos = place;
            }
            return Ok(true);
        }
        self.follow(self.pos);
        self.take_aim();
        let selecting = self.anchor.is_some() && !matches!(command, WindowCommand::Visit(_));
        let result = self.window_command(command, out);
        self.fit();
        self.locate();
        self.number_window();
        self.editor.selected_from = self.anchor.map(|(from, _)| (from.row, from.col));
        if selecting && self.anchor.is_none() {
            // Measured: Visual mode ended with that, also for the rest of the script.
            self.editor.mode = self.mode_name();
        }
        self.editor.went = Some((self.pos.row, Some(self.pos.col)));
        if returns {
            // The cursor is where it was, and its column too, unless a command moves it yet.
            (self.editor.went, self.editor.typed) = (None, true);
        }
        std::mem::swap(&mut self.editor, editor);
        result
    }

    /// The cell of the cursor in the current window.
    pub(crate) fn cursor_cell(&self) -> (usize, usize) {
        let (down, col) = self.cell(&self.rows(), self.pos);
        let row = self.editor.fold_start(self.pos.row);
        (
            self.between(self.top, row) + self.missing_above(row) + self.texts_shown(row) + down,
            col,
        )
    }

    /// The row in the window, the first and the last column, and the column of the cursor for a
    /// character that is on the screen.
    pub(crate) fn cells_of(&mut self, at: Pos, height: usize) -> Option<[usize; 4]> {
        let here = (self.pos, self.top, self.skip, self.left, self.aim);
        let own = std::mem::replace(&mut self.height, height);
        self.follow(self.pos);
        let row = self.editor.fold_start(at.row);
        let shows = (self.top..=self.last_shown()).contains(&row);
        self.pos = self.clamp(at, true);
        let cells = shows.then(|| {
            let rows = self.rows_of(self.pos.row);
            let (line, wide) = (self.line(self.pos.row), rows.width.max(1));
            let end = crate::motion::next(line, self.pos.col).min(line.len());
            let width = self.editor.width_between(line, self.pos.col, end).max(1);
            let start = rows.place(line, self.pos.col).start;
            let skip = if row == self.top { self.skip } else { 0 };
            let skip = skip.saturating_sub(self.texts_above(row));
            let (down, col) = match rows.wrap {
                true => ((start / wide).checked_sub(skip)?, start % wide),
                false => (0, start.checked_sub(self.left).filter(|col| *col < wide)?),
            };
            let col = self.margin() + col;
            let cursor = self.cursor_column(&rows, self.pos).saturating_sub(start);
            // Measured: a tab that goes on in the next row has its last columns past the screen.
            let down = down + self.missing_above(row) + self.texts_shown(row);
            Some([
                self.between(self.top, row) + down,
                col,
                col + width - 1,
                col + cursor,
            ])
        });
        (self.pos, self.top, self.skip, self.left, self.aim) = here;
        self.height = own;
        cells.flatten()
    }

    /// Remember how far down its window the cursor is, unless only the window's size changed.
    pub(crate) fn take_aim(&mut self) {
        let (row, col) = self.cursor_cell();
        // Where scrolloff scrolls because of a new size, the place is still the old one.
        let kept = std::mem::take(&mut self.aim.resized) || row == self.aim.row;
        if !kept || self.aim.part.1 == 0 {
            self.aim.part = (2 * row + 1, 2 * self.height.max(1));
        }
        (self.aim.row, self.aim.col) = (row, col);
    }

    /// Give the current window its size. The cursor stays as far down in it as it was.
    pub(crate) fn resized(&mut self, height: usize, cols: usize) {
        let old = std::mem::replace(&mut self.height, height);
        let (part, whole) = self.aim.part;
        if old != height && whole != 0 {
            self.editor.window_changed(height);
            // Measured: a text that has room for all of its lines stays at the top.
            if self.top > 1 || self.end() > height {
                let row = (part * height).div_ceil(whole).max(1) - 1;
                let within = self.row_in_line(self.pos);
                // Measured: the lines are folded as before, and only then get their width.
                let line = self.editor.fold_start(self.pos.row);
                self.top = self.under(line, row.saturating_sub(within));
                self.skip = 0;
                self.aim.row = row;
            }
            self.aim.resized = !std::mem::take(&mut self.aim.made);
        }
        self.cols = cols;
        self.editor.text_width = Some(self.rows().width);
        if self.skip > 0 {
            // The line at the top can be shorter now, or another one.
            let hidden = self.tall(self.top).saturating_sub(self.height);
            self.skip = self.skip.min(hidden);
        }
    }

    /// Where the windows are. Where the screen has no room for all of them the current one
    /// has it, and the others come back when there is.
    pub(crate) fn places(&mut self) -> Vec<Place> {
        let (rows, cols) = self.room();
        let last = self.editor.num("laststatus");
        let current = self.windows.current;
        let layout = self.layout();
        let mut all = match layout.fit(rows, cols) {
            true => layout.places(last),
            false => Layout::new(current, rows, cols).places(last),
        };
        for place in &mut all {
            place.bar = place.height > 0 && self.has_bar(place.id);
            place.row += usize::from(place.bar);
            place.height -= usize::from(place.bar);
        }
        all
    }
    /// Whether a window has menus in its first row.
    fn has_bar(&self, id: usize) -> bool {
        self.editor.has_bar(crate::scripted::FIRST_WINDOW + id)
    }

    /// The files that the other windows show.
    pub(crate) fn files_shown(&self) -> Vec<usize> {
        let ids = self.windows.others.keys();
        ids.map(|id| self.windows.others[id].file).collect()
    }

    /// Give the current window the place that it has on the screen now.
    pub(crate) fn fit(&mut self) {
        let rows = self.room().0;
        let current = self.windows.current;
        let places = self.places();
        let Some(place) = places.iter().find(|place| place.id == current) else {
            return;
        };
        let most = match (self.windows.are_many(), self.editor.open_mode()) {
            (true, _) => rows,
            (_, true) => 1,
            _ => self.lowered.unwrap_or(rows),
        };
        self.resized(place.height.min(most).max(1), place.width);
        self.windows.entered = self.top;
    }

    /// Scroll the window to a place in its text.
    fn show(&mut self, here: Pos) {
        self.follow(here);
        let layout = self.rows();
        if !layout.wrap {
            self.scroll_sideways(&layout, here);
        }
        if self.previewed.is_none() {
            self.settled_at = Some(here);
            self.take_aim();
        }
    }

    /// Do without a screen that nobody would see, because the next key is there: only scroll as
    /// far as the text would. Returns whether that can be, which it is not when something is
    /// over the text or waits for an answer.
    pub(crate) fn skip_frame(&mut self, next: &bu_screen::Key) -> bool {
        let covered = self.pager.is_some() || self.covered.is_some();
        let busy = self.show_match.is_some() || self.previewed.is_some() || self.alert;
        let completes = self.insertion.prefix.is_some() || self.insertion.completion.is_some();
        let asks = self.editor.question().is_some() || completes;
        if covered || busy || asks || self.screen.0 == 0 || self.editor.flag("slowopen") {
            return false;
        }
        if self.asking.is_some() {
            // The text stays where it is. The whole line shows before the key that ends it.
            return matches!(next, bu_screen::Key::Byte(b' '..));
        }
        self.arrange();
        self.show(self.pos);
        true
    }

    /// Note what is selected, for the windows that show it without being the one it is made in.
    pub(crate) fn note_selected(&mut self) {
        self.windows.selected = self.anchor.map(|(anchor, shape)| {
            let ends = self.taken(anchor, shape);
            (self.editor.number(), shape, ends, self.block())
        });
    }

    /// Draw the windows and their status lines.
    pub(crate) fn draw(&mut self, here: Pos) -> Drawn {
        let (rows, cols) = self.room();
        let places = self.places();
        self.drawing = Some(self.mode_name());
        let mut drawn = Drawn {
            lines: vec![Vec::new(); rows],
            ..Default::default()
        };
        if self.anchor.is_some() || self.asking.is_none() {
            self.note_selected();
        }
        self.compare_windows();
        self.fit_programs(&places);
        self.bind_windows(here, &places);
        for place in &places {
            // Beside a window is a line, up to its last status line.
            let beside = match place.col + place.width < cols {
                true if place.joined => Some(b' '),
                true => Some(b'|'),
                false => None,
            };
            if place.id == self.windows.current {
                self.show(here);
                let (row, col) = self.draw_window(place, here, beside, &mut drawn, true);
                drawn.corner = (place.row, place.col);
                drawn.cursor = (place.row + row, place.col + col);
                continue;
            }
            self.in_window(place, |vi| {
                vi.draw_window(place, vi.pos, beside, &mut drawn, false)
            });
        }
        if self.tab_rows() > 0 {
            let here = self.pos;
            self.work_out(&[2]);
            let own = self.formatted("tabline", cols, here, &self.ruler(here));
            let fill = self.look_of(Part::TabLineFill);
            let line = own.map(|line| self.framed(&line, cols, None, fill));
            drawn
                .lines
                .insert(0, line.unwrap_or_else(|| self.tab_line(cols).0));
            drawn.cursor.0 += 1;
            drawn.corner.0 += 1;
        }
        if self.editor.flag("title") {
            self.work_out(&[3]);
        }
        self.drawing = None;
        drawn
    }

    fn binds(&self) -> bool {
        let bound = self.editor.flag("scrollbind") || self.editor.flag("cursorbind");
        bound && self.windows.are_many()
    }

    /// The bound windows follow what the keys do from here on.
    pub(crate) fn start_bound(&mut self) {
        if self.binds() {
            self.windows.leader = self.windows.current;
            self.windows.bound_at = Some(self.pos);
        }
    }

    /// Bring the bound windows along after the keys of :normal. Measured: a script finds them
    /// there, before there is a new screen.
    pub(crate) fn move_bound(&mut self) {
        if self.binds() && !self.inserting && self.op.is_none() {
            self.compare_windows();
            let places = self.places();
            self.bind_windows(self.pos, &places);
        }
    }

    /// Bring the windows with scrollbind to where this one has scrolled, and the cursors of those
    /// with cursorbind to the place of this one's: Vim's reference manual, scroll-binding.
    fn bind_windows(&mut self, here: Pos, places: &[Place]) {
        let options = self.editor.value("scrollopt");
        let has = |name: &[u8]| options.split(|&b| b == b',').any(|part| part == name);
        let (down, across, jumps) = (has(b"ver"), has(b"hor"), has(b"jump"));
        let (scrolls, moves) = (
            self.editor.flag("scrollbind"),
            self.editor.flag("cursorbind"),
        );
        let entered = self.windows.leader != self.windows.current;
        self.windows.leader = self.windows.current;
        // Measured: the cursors go together when a command moves this one, and not when only the
        // text scrolled or this window was entered.
        let rolled = self.windows.rolled.take();
        let old = self.windows.bound_at.replace(here);
        let still = old.is_none_or(|old| old == here) || rolled == Some(here);
        // Measured: they do too when the option is set.
        let set = moves && !self.leads;
        self.leads = moves;
        let moves = moves && (set || !entered && !still);
        self.bound = self.bound.filter(|_| scrolls && down);
        if !scrolls && !moves || self.previewed.is_some() {
            return;
        }
        self.show(here);
        let top = self.top as isize;
        let kept = self.bound.filter(|_| jumps || !entered);
        let by = top - kept.unwrap_or(top);
        // :syncbind: all are at the same line now.
        let binds = std::mem::take(&mut self.binds) && scrolls && down;
        self.bound = (scrolls && down).then_some(top);
        let left = self.left;
        let compares = self.editor.compared_version();
        let (common, own) = (self.common_top(), self.editor.number());
        for place in places {
            self.in_window(place, |vi| {
                let compares = compares > 0 && vi.editor.compared_version() == compares;
                let moves = moves && vi.editor.flag("cursorbind");
                let there = vi.editor.matching_line(own, here.row).filter(|_| compares);
                if compares {
                    vi.editor.update_folds();
                }
                if compares && scrolls && down && vi.editor.flag("scrollbind") {
                    vi.scroll_beside(common);
                }
                if let Some(row) = there.filter(|_| moves) {
                    // Measured: scrolloff does not move it from there.
                    let row = row.min(vi.end());
                    vi.pos = vi.clamp(Pos::new(row, here.col), false);
                    vi.scrolled = Some((vi.top, vi.editor.fold_start(row)));
                    vi.take_aim();
                }
                let by = if compares { 0 } else { by };
                let at = vi.top as isize;
                let by = if binds { 0 } else { by };
                let from = if binds { Some(top) } else { vi.bound };
                vi.bound = (vi.editor.flag("scrollbind") && down).then(|| from.unwrap_or(at) + by);
                if let Some(bound) = vi.bound.filter(|_| scrolls && (by != 0 || binds)) {
                    let top = usize::try_from(bound).unwrap_or(1).clamp(1, vi.end());
                    vi.top = vi.editor.fold_start(top);
                    vi.skip = 0;
                    let row = vi.within(vi.pos.row);
                    vi.pos = vi.clamp(Pos::new(row, vi.pos.col), false);
                }
                if scrolls && across && vi.editor.flag("scrollbind") {
                    vi.left = left;
                    // The cursor stays in view.
                    let (rows, line) = (vi.rows_of(vi.pos.row), vi.line(vi.pos.row));
                    if !rows.wrap && rows.place(line, vi.pos.col).start < left {
                        let at = rows.at_column(line, left);
                        let hidden = rows.place(line, at).start < left;
                        vi.pos.col = if hidden {
                            crate::motion::next(line, at)
                        } else {
                            at
                        };
                    }
                }
                if moves && there.is_none() {
                    vi.pos = vi.clamp(Pos::new(here.row.min(vi.end()), here.col), false);
                    vi.follow(vi.pos);
                }
            });
        }
    }

    /// Draw the window whose state is here. Returns where its cursor is, from 1.
    fn draw_window(
        &mut self,
        place: &Place,
        here: Pos,
        beside: Option<u8>,
        drawn: &mut Drawn,
        current: bool,
    ) -> (usize, usize) {
        self.work_out(if place.status { &[0, 1] } else { &[1] });
        self.tell_folds();
        let screen = self
            .editor
            .terminal_screen(self.editor.number(), place.height, place.width);
        let (text, cursor) = match screen {
            Some(shown) => {
                let (row, col) = shown.cursor;
                (crate::terminal::painted(shown), (row + 1, col + 1))
            }
            None => self.text_rows(here, current),
        };
        let behind = match self.editor.value("wincolor") {
            b"" => Look::NONE,
            name => self.editor.colors.named(name),
        };
        let tint = |row: Painted| match behind == Look::NONE {
            true => row,
            false => Painted {
                text: tinted(
                    &row.text,
                    behind,
                    Look::NONE,
                    place.width.saturating_sub(row.cells),
                ),
                cells: place.width,
            },
        };
        if place.bar {
            let line = &mut drawn.lines[place.row - 1];
            line.extend(self.bar_row(place));
            if beside.is_some() {
                let vert = self.fill_chars().vert.to_string();
                line.extend(dressed(self.look_of(Part::VertSplit), vert.as_bytes()));
            }
        }
        let mut text = text.into_iter().map(tint);
        for line in &mut drawn.lines[place.row..][..place.height] {
            let row = text.next().unwrap_or_default();
            line.extend(row.text);
            if beside.is_some() {
                let blank = place.width.saturating_sub(row.cells);
                line.resize(line.len() + blank, b' ');
                let vert = self.fill_chars().vert.to_string();
                line.extend(dressed(self.look_of(Part::VertSplit), vert.as_bytes()));
            }
        }
        let width = if place.status {
            place.width
        } else {
            self.screen.1.max(1)
        };
        let shown = self.editor.flag("ruler") || !self.editor.value("statusline").is_empty();
        let ruler = shown.then(|| self.own_ruler(width, place.status, here));
        let own = ruler.as_ref().filter(|_| place.status);
        let own = own.and_then(|ruler| self.formatted("statusline", width, here, ruler));
        let ruler = ruler.filter(|_| self.editor.flag("ruler"));
        if place.status {
            let look = self.look_of(match current {
                true => Part::StatusLine,
                false => Part::StatusLineNC,
            });
            let line = own.unwrap_or_else(|| self.status_line(width, ruler.as_ref()));
            let line = self.framed(&line, width, beside, look);
            drawn.lines[place.row + place.height].extend(line);
        } else if place.col == 0 || current {
            drawn.ruler = ruler;
        }
        cursor
    }

    /// The value of a field of statusline, rulerformat, or tabline: Vim's reference manual,
    /// statusline. What there is none of has no text.
    fn field(&self, key: u8, here: Pos, ruler: &Ruler) -> Value {
        let editor = &self.editor;
        let name = editor.name_of(editor.number()).unwrap_or_default();
        let name = |full: bool| match name {
            b"" => editor.called(editor.number()).to_vec(),
            _ if full => bu_lines::without_controls(&bu_lines::from_home(bu_lines::absolute(name))),
            _ => bu_lines::without_controls(name),
        };
        let (changed, fixed) = (editor.buffer.modified(), !editor.flag("modifiable"));
        let changes = [if changed { "+" } else { "" }, if fixed { "-" } else { "" }].concat();
        let boxed = |text: &str| match text {
            "" => String::new(),
            _ => format!("[{text}]"),
        };
        let line = self.line(here.row);
        let code = match line[here.col.min(line.len())..].units().next() {
            None => 0,
            Some(Unit::Scalar(c)) => c as usize,
            Some(Unit::Invalid(b)) => b.into(),
        };
        let empty = line.is_empty() && !self.inserting;
        let (row, column) = ruler.place;
        let lines = editor.buffer.len();
        let text = match key {
            b'f' => return Value::Text(name(false)),
            b'F' => return Value::Text(name(true)),
            b't' => {
                let mut name = name(false);
                let at = name.iter().rposition(|&b| b == b'/');
                name.drain(..at.map_or(0, |at| at + 1));
                return Value::Text(name);
            }
            b'm' => boxed(&changes),
            b'k' => match editor.language_shown() {
                Some(name) => return Value::Text([b"<", &name[..], b">"].concat()),
                None => return Value::Text(Vec::new()),
            },
            b'M' if !changes.is_empty() => format!(",{changes}"),
            b'h' if editor.is_help(editor.number()) => "[Help]".into(),
            b'H' if editor.is_help(editor.number()) => ",HLP".into(),
            b'q' if editor.is_list() => return Value::Text(name(false)),
            b'w' if editor.flag("previewwindow") => "[Preview]".into(),
            b'W' if editor.flag("previewwindow") => ",PRV".into(),
            b'r' if editor.readonly() => "[RO]".into(),
            b'R' if editor.readonly() => ",RO".into(),
            b'y' | b'Y' if !editor.value("filetype").is_empty() => {
                let kind = String::from_utf8_lossy(editor.value("filetype"));
                match key {
                    b'y' => format!("[{kind}]"),
                    _ => format!(",{}", kind.to_uppercase()),
                }
            }
            b'a' => editor.argument_place(),
            b'P' => ruler.progress.clone(),
            b'V' if empty => "-1".into(),
            b'V' if column != here.col + 1 => format!("-{column}"),
            b'n' => return Value::Number(editor.number()),
            b'l' => return Value::Number(row),
            b'L' => return Value::Number(lines),
            b'c' => return Value::Number(if empty { 0 } else { here.col + 1 }),
            b'v' => return Value::Number(column),
            b'p' => return Value::Number(100 * row / lines.max(1)),
            b'b' | b'B' => return Value::Number(code),
            b'o' | b'O' => {
                let start = editor.buffer.bytes_before(here.row.min(lines + 1));
                return Value::Number(if lines == 0 { 0 } else { start + here.col + 1 });
            }
            _ => String::new(),
        };
        Value::Text(text.into_bytes())
    }
    /// The line that an option asks for, if it has a format.
    pub(crate) fn formatted(
        &self,
        option: &str,
        cols: usize,
        here: Pos,
        ruler: &Ruler,
    ) -> Option<Shown> {
        let items = self.line_format(option);
        let value = |key: &Key<'_>| match key {
            Key::Field(key) => self.field(*key, here, ruler),
            Key::Value(text) => Value::Text(text.to_vec()),
        };
        (!items.is_empty()).then(|| show(items, cols, &value))
    }
    /// The look of a part of such a line, which has a look of its own.
    fn marked_look(&self, mark: &Mark, line: Look, last: Look) -> Look {
        let colors = &self.editor.colors;
        match mark {
            Mark::Usual => line,
            Mark::User(number) => colors.user(*number, line),
            // Measured: a name that no group has changes nothing.
            Mark::Label { .. } => last,
            Mark::Group(name) if !colors.knows(name) => last,
            Mark::Group(name) => colors.named(name),
        }
    }

    /// A line of its own below a window or above all of them, as wide as they are.
    fn framed(&self, line: &Shown, width: usize, beside: Option<u8>, look: Look) -> Vec<u8> {
        let (mut out, mut used, mut last) = (Vec::new(), 0, look);
        let parts = line.parts();
        let count = parts.len();
        for (n, (text, mark)) in parts.into_iter().enumerate() {
            last = self.marked_look(mark, look, last);
            let mut text = one_row(&bu_lines::without_controls(text), 0, width - used);
            used += PLAIN.width(&text);
            if n + 1 == count {
                text.resize(text.len() + width.saturating_sub(used), b' ');
                if beside.is_some() && last == look {
                    text.extend(beside);
                } else {
                    out.extend(dressed(last, &text));
                    text = beside.into_iter().collect();
                    last = look;
                }
            }
            out.extend(dressed(last, &text));
        }
        out
    }

    /// The ruler of the last row.
    pub(crate) fn last_ruler(&self, ruler: &Ruler, gap: usize) -> Vec<u8> {
        let mut last = Look::NONE;
        let line = ruler.show(gap);
        let part = |(text, mark): (&[u8], &Mark)| {
            last = self.marked_look(mark, Look::NONE, last);
            let text = bu_lines::without_controls(text);
            dressed(last, &one_row(&text, 0, PLAIN.width(&text).max(1)))
        };
        line.parts().into_iter().flat_map(part).collect()
    }

    /// The ruler, for the last row of the screen or for a row of `width` columns.
    fn own_ruler(&self, width: usize, status: bool, here: Pos) -> Ruler {
        let mut ruler = self.ruler(here);
        if let Some(asked) = asked_width(self.line_format("rulerformat")) {
            ruler.space = asked + 1;
        }
        // The last row leaves its last column alone.
        let taken = ruler.start(width) + usize::from(!status);
        let room = width.saturating_sub(taken);
        ruler.own = self.formatted("rulerformat", room, here, &ruler);
        ruler
    }

    /// The rows for messages and the command line at the end of the screen: Vim's reference
    /// manual, cmdheight.
    pub(crate) fn message_rows(&self) -> usize {
        let least = match self
            .windows
            .layout
            .as_ref()
            .filter(|_| self.windows.are_many())
        {
            Some(layout) => layout.least(),
            None => 1 + usize::from(self.editor.num("laststatus") > 1),
        };
        let most = self.screen.0.saturating_sub(self.tab_rows() + least);
        self.editor.num("cmdheight").min(most).max(1)
    }

    /// The rows of the screen above those for messages, and its columns.
    fn room(&self) -> (usize, usize) {
        let (rows, cols) = match self.screen {
            (0, _) | (_, 0) => (24, 80),
            screen => screen,
        };
        let rows = (rows.max(2) - self.message_rows()).saturating_sub(self.tab_rows());
        (rows.max(1), cols)
    }

    /// The line below a window: Vim's reference manual, status-line.
    fn status_line(&self, width: usize, ruler: Option<&Ruler>) -> Shown {
        let mut name = self.editor.called(self.editor.number()).to_vec();
        let (modified, readonly) = (self.editor.buffer.modified(), self.editor.readonly());
        let help = self.editor.is_help(self.editor.number());
        let preview = self.editor.flag("previewwindow");
        if let Some(state) = self.editor.terminal_state(self.editor.number()) {
            name.extend(b" [");
            name.extend(state);
            name.push(b']');
            return self.beside_ruler(name, width, ruler);
        }
        if modified || readonly || help || preview {
            name.push(b' ');
        }
        if help {
            name.extend(b"[Help]");
        }
        if preview {
            name.extend(b"[Preview]");
        }
        if modified {
            name.extend(b"[+]");
        }
        if readonly {
            name.extend(b"[RO]");
        }
        self.beside_ruler(name, width, ruler)
    }
    fn beside_ruler(&self, mut name: Vec<u8>, width: usize, ruler: Option<&Ruler>) -> Shown {
        let start = ruler.map_or(0, |ruler| ruler.start(width));
        let room = if ruler.is_some() { start } else { width }.saturating_sub(1);
        let cells = PLAIN.width(&name);
        if cells >= room {
            name = [b"<", &one_row(&name, cells + 1 - room.max(1), cells)[..]].concat();
            name = one_row(&name, 0, room.max(1));
        }
        let mut line = name;
        // Measured: the keymap is right before the ruler, if it has room there.
        if let Some(name) = self.editor.language_shown() {
            let name = [b"<", &name[..], b">"].concat();
            let end = if ruler.is_some() { start } else { width }.saturating_sub(1);
            let used = PLAIN.width(&line);
            if let Some(at) = end.checked_sub(PLAIN.width(&name)).filter(|at| *at > used) {
                line.resize(line.len() + at - used, b' ');
                line.extend(name);
            }
        }
        if let Some(ruler) = ruler {
            let used = PLAIN.width(&line);
            line.resize(line.len() + start.saturating_sub(used), b' ');
            let gap = (width - start).saturating_sub(3).min(15);
            let shown = ruler.show(gap);
            let marks = shown.marks.into_iter();
            let marks = marks.map(|(at, mark)| (line.len() + at, mark)).collect();
            line.extend(shown.text);
            return Shown { text: line, marks };
        }
        line.into()
    }
}

/// What happens to the window that another is entered from.
#[derive(Clone, Copy)]
pub(crate) enum Leave {
    Open,
    Closed { force: bool, hide: bool },
}

fn side(key: u8) -> Side {
    match key {
        b'h' => Side::Left,
        b'j' => Side::Down,
        b'k' => Side::Up,
        _ => Side::Right,
    }
}
