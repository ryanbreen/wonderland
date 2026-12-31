//! An event, a timer, a function, an expression, or a mapping with <Cmd> can change the text, and
//! close windows, tab pages, and buffers. What was looked up before it runs is another thing after
//! it, or gone, so no index is kept over it. A window, a tab page, and a buffer have a number that
//! never changes, and so does a line: they are kept, and looked up again. The places of the editor
//! itself are looked up at the end of `run_command`, through which every script runs.
use crate::{
    edit::{Awaited, Result, Visual},
    insert::Insertion,
    motion::{Pos, Shape},
    prompt::Prompt,
    select::Select,
};
use bu_lines::Text;
use bu_screen::Key;
use std::io;

/// A line of a file that can change: its identity, and where it was.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Line {
    pub id: Option<u64>,
    pub row: usize,
}

/// A place in the text of a file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spot {
    file: usize,
    line: Line,
    col: usize,
}

/// The places that the editor itself has.
const PLACES: usize = 12;
pub(crate) struct Kept([Option<(Pos, Spot)>; PLACES]);

/// What the user is in the middle of. A script that types keys, or that looks at another window,
/// starts with a command of its own, and this goes on after it.
#[derive(Default)]
pub(crate) struct Mode {
    inserting: bool,
    fired: bool,
    insertion: Insertion,
    told: &'static str,
    asking: Option<u8>,
    prompt: Prompt,
    outer: Option<(u8, Vec<u8>, usize)>,
    gathered: (Vec<u8>, Vec<Vec<u8>>),
    commanding: Option<Vec<u8>>,
    filtering: bool,
    search_start: Option<Pos>,
    previewed: Option<(usize, usize)>,
    op: Option<(u8, usize)>,
    count: usize,
    zsize: usize,
    prefix: Option<u8>,
    register: Option<u8>,
    naming: bool,
    partial: Vec<u8>,
    awaited: Option<Awaited>,
    force: Option<Shape>,
    beyond: bool,
    keys: Vec<Key>,
    /// The selection, where another window is entered. A script that types keys has it.
    anchor: Option<(Pos, Shape)>,
    select: Select,
    selected_to_end: bool,
    ahead: bool,
}

/// A look at another window, which ends in the one where it started.
pub(crate) struct Visit {
    /// That window, its file, the window before it, its tab page, and the page before that.
    home: usize,
    file: usize,
    before: usize,
    page: usize,
    last_page: usize,
    /// Another tab page that is entered for it: its number, its current window, and the one
    /// before that.
    there: Option<[usize; 3]>,
    mode: Mode,
    kept: Kept,
    /// What a window forgets when another text comes into it.
    watched: Option<(u64, Text, usize)>,
    original: Option<(u64, Text, usize)>,
    watched_lines: usize,
    made: (usize, usize),
}

impl Visual {
    pub(crate) fn line_at(&self, row: usize) -> Line {
        Line {
            id: self.editor.buffer.line_id(row),
            row,
        }
    }

    /// Where a line is now. One that is gone leaves its place to the one after it.
    pub(crate) fn find_line(&self, line: Line) -> usize {
        let buffer = &self.editor.buffer;
        let found = line.id.and_then(|id| match buffer.line_id(line.row) {
            Some(same) if same == id => Some(line.row),
            _ => buffer.position_near(id, line.row),
        });
        found.unwrap_or(line.row).clamp(1, self.end())
    }

    /// A place of the text that is here, to find it again after commands of a script.
    pub(crate) fn keep_spot(&self, pos: Pos) -> Spot {
        Spot {
            file: self.editor.number(),
            line: self.line_at(pos.row),
            col: pos.col,
        }
    }
    /// Where that is now, which can be after the last character. In another text it is the same
    /// line and column, as far as there are so many.
    pub(crate) fn find_spot(&self, spot: Spot) -> Pos {
        let row = match spot.file == self.editor.number() {
            true => self.find_line(spot.line),
            false => spot.line.row,
        };
        self.clamp(Pos::new(row, spot.col), true)
    }

    /// The places that the editor keeps from one key to the next, but for the cursor.
    fn places_kept(&mut self) -> [Option<&mut Pos>; PLACES] {
        let [start, before, completed, from, completes] = self.insertion.places();
        [
            self.anchor.as_mut().map(|(place, _)| place),
            self.entry.as_mut(),
            self.changed.as_mut(),
            self.show_match.as_mut(),
            self.search_start.as_mut(),
            self.settled_at.as_mut(),
            Some(&mut self.origin),
            start,
            before,
            completed,
            from,
            completes,
        ]
    }
    pub(crate) fn keep_places(&mut self) -> Kept {
        let places = self.places_kept().map(|place| place.map(|place| *place));
        Kept(places.map(|place| place.map(|place| (place, self.keep_spot(place)))))
    }
    /// Look those places up again. One that the commands themselves set has only to be in the
    /// text.
    pub(crate) fn find_places(&mut self, kept: &Kept) {
        let mut places = self.places_kept().map(|place| place.map(|place| *place));
        for (place, before) in places.iter_mut().zip(&kept.0) {
            if let Some(place) = place {
                *place = match before {
                    Some((old, spot)) if old == place => self.find_spot(*spot),
                    _ => self.clamp(*place, true),
                };
            }
        }
        for (place, new) in self.places_kept().into_iter().zip(places) {
            if let Some((place, new)) = place.zip(new) {
                *place = new;
            }
        }
        self.top = self.top.clamp(1, self.end());
    }
    /// The cursor is where commands left it. What goes by its place has to fit that.
    pub(crate) fn settle_place(&mut self) {
        self.pos = self.clamp(self.pos, true);
        if self.insertion.start.row == self.pos.row && self.insertion.start.col > self.pos.col {
            self.insertion.start = self.pos;
        }
        let completes = |start: Pos| start.row == self.pos.row && start.col <= self.pos.col;
        if self
            .insertion
            .completes_from()
            .is_some_and(|start| !completes(start))
        {
            // The text that it would replace is not before the cursor any more.
            self.insertion.completion = None;
        }
    }

    /// Whether keys that a script types would go into something that is not done.
    pub(crate) fn is_within(&self) -> bool {
        self.inserting
            || self.asking.is_some()
            || self.is_operating()
            || self.is_taking_a_character()
            || self.count > 0
            || self.naming
    }
    /// Put that aside, and the selection too where another window is entered.
    pub(crate) fn hold_mode(&mut self, selection: bool) -> Mode {
        use std::mem::take;
        let last = self.insertion.last.clone();
        let mut mode = Mode {
            told: self.watch.tell_mode("n"),
            inserting: take(&mut self.inserting),
            fired: take(&mut self.fired),
            insertion: take(&mut self.insertion),
            asking: self.asking.take(),
            prompt: self.prompt.hold(),
            outer: self.outer.take(),
            gathered: take(&mut self.gathered),
            commanding: self.commanding.take(),
            filtering: take(&mut self.filtering),
            search_start: self.search_start.take(),
            previewed: self.previewed.take(),
            op: self.op.take(),
            count: take(&mut self.count),
            zsize: take(&mut self.zsize),
            prefix: self.prefix.take(),
            register: self.register.take(),
            naming: take(&mut self.naming),
            partial: take(&mut self.partial),
            awaited: self.awaited.take(),
            force: self.force.take(),
            beyond: take(&mut self.beyond),
            keys: take(&mut self.keys),
            ..Mode::default()
        };
        self.insertion.last = last;
        if selection {
            mode.anchor = self.anchor.take();
            mode.select = take(&mut self.select);
            mode.selected_to_end = take(&mut self.selected_to_end);
            mode.ahead = take(&mut self.ahead);
        }
        mode
    }
    /// Go on with it.
    pub(crate) fn resume_mode(&mut self, mode: Mode, selection: bool) {
        self.watch.tell_mode(mode.told);
        (self.inserting, self.fired) = (mode.inserting, mode.fired);
        self.insertion = mode.insertion;
        self.asking = mode.asking;
        self.prompt.resume(mode.prompt);
        (self.outer, self.gathered) = (mode.outer, mode.gathered);
        (self.commanding, self.filtering) = (mode.commanding, mode.filtering);
        (self.search_start, self.previewed) = (mode.search_start, mode.previewed);
        (self.op, self.count, self.zsize) = (mode.op, mode.count, mode.zsize);
        (self.prefix, self.register) = (mode.prefix, mode.register);
        (self.naming, self.partial) = (mode.naming, mode.partial);
        (self.awaited, self.force) = (mode.awaited, mode.force);
        (self.beyond, self.keys) = (mode.beyond, mode.keys);
        if selection {
            (self.anchor, self.select) = (mode.anchor, mode.select);
            (self.selected_to_end, self.ahead) = (mode.selected_to_end, mode.ahead);
        }
    }

    /// Make another window the current one for a while. No event comes from that, and nothing gets
    /// another size.
    pub(crate) fn visit(&mut self, id: usize, out: &mut dyn io::Write) -> Result<bool> {
        let Some(page) = self.windows.page_of(id) else {
            return Ok(false);
        };
        let kept = self.keep_places();
        let visit = Visit {
            home: self.windows.current,
            file: self.editor.number(),
            before: self.windows.before,
            page: self.windows.page_id(),
            last_page: self.windows.last_page(),
            there: self.windows.waiting_on(page),
            mode: self.hold_mode(true),
            kept,
            watched: self.watched.clone(),
            original: self.original.clone(),
            watched_lines: self.watched_lines,
            made: self.made,
        };
        self.visits.push(visit);
        self.windows.quiet = true;
        let result = self.go_to_window(id, out);
        self.windows.quiet = false;
        if result != Ok(true) {
            self.end_visit(out)?;
        }
        result
    }
    /// Go back from there. Cursor, mode, and selection are as they were, wherever their lines are
    /// now. If the window is gone, what the user was typing goes on in the one that is here.
    pub(crate) fn end_visit(&mut self, out: &mut dyn io::Write) -> Result<bool> {
        let Some(visit) = self.visits.pop() else {
            return Ok(false);
        };
        self.unselect();
        self.windows.quiet = true;
        if let Some([page, current, before]) = visit.there {
            if self.windows.page_id() == page {
                self.go_to_window(current, out)?;
            }
            self.windows.restore(page, Some(current), before);
        }
        let back = self.go_to_window(visit.home, out);
        self.windows.quiet = false;
        self.windows.restore(visit.page, None, visit.before);
        self.windows.set_last_page(visit.last_page);
        let same = back == Ok(true) && self.editor.number() == visit.file;
        self.resume_mode(visit.mode, true);
        if same {
            (self.watched, self.original) = (visit.watched, visit.original);
            (self.watched_lines, self.made) = (visit.watched_lines, visit.made);
        } else {
            // Measured: Insert mode goes on in the window that is left, and Visual mode ends.
            self.anchor = None;
            self.insertion.moved_to(self.pos);
        }
        self.find_places(&visit.kept);
        self.settle_place();
        if !self.may_pass() {
            self.pos = self.clamp(self.pos, false);
        }
        back
    }
    /// Whether the cursor can be after the last character of its line.
    pub(crate) fn may_pass(&self) -> bool {
        self.inserting || self.beyond || self.anchor.is_some() || self.insertion.once.is_some()
    }
}
