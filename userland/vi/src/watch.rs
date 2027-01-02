//! What events are told of the keys and the windows: Vim's reference manual, autocmd.txt. The
//! commands run once a key is done, and those that a text shows only while someone types come
//! when no more keys wait.
use crate::edit::{Result, Visual, TEXT};
use crate::motion::Pos;
use bu_lines::Editor;
use std::{
    collections::BTreeMap,
    io,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Watch {
    /// The mode that ModeChanged was told last.
    mode: &'static str,
    /// The window, the file, and the place where the cursor was.
    place: Option<(usize, usize, Pos)>,
    /// The file and the state of its text.
    text: Option<(usize, u64)>,
    /// The command line that is typed.
    prompt: Option<(u8, Vec<u8>, usize)>,
    /// The menu that CompleteChanged was told of.
    menu: Option<(usize, Vec<u8>, Option<usize>)>,
    /// The one whose selected match was explained.
    pub(crate) info: Option<(usize, Vec<u8>, Option<usize>)>,
    /// What each window showed: its width, its height, and what is at its corner.
    windows: Option<BTreeMap<usize, [i64; 5]>>,
    /// When the last key came, and whether the events of a rest had their turn since.
    key: Option<Instant>,
    held: bool,
    safe: bool,
}

impl Watch {
    /// Say which mode ModeChanged knows. Returns the one before.
    pub(crate) fn tell_mode(&mut self, mode: &'static str) -> &'static str {
        std::mem::replace(&mut self.mode, mode)
    }
}

impl Visual {
    /// Run something of the editor for an event, wherever the cursor is.
    pub(crate) fn tell_all(
        &mut self,
        run: impl FnOnce(&mut Editor, &mut dyn io::Write) -> Result<()>,
        out: &mut dyn io::Write,
    ) {
        let (place, version) = (self.pos, self.editor.buffer.revision());
        let result = self.run_unseen(|editor| run(editor, out));
        if self.inserting && (self.pos != place || self.editor.buffer.revision() != version) {
            self.insertion.moved_to(self.pos);
        }
        if let Err(error) = result.or_else(|error| self.editor.keep_thrown(error)) {
            self.complain(error);
        }
    }
    /// A key is done: the events that came meanwhile, and those that the key itself is for.
    pub(crate) fn watch_key(&mut self, out: &mut dyn io::Write) {
        if self.editor.has_coming() {
            self.tell_all(Editor::run_coming, out);
        }
        self.take_offers();
        if !self.normal {
            self.watch_info(out);
        }
        self.watch_completion(out);
        self.watch_prompt(out);
        self.watch_mode(out);
        if !self.normal {
            if self.editor.listens() {
                self.tell_all(Editor::tell_listeners, out);
            }
            self.watch_popups(out);
        }
        // Measured: what :normal types is a part of its command.
        let ready = self.idle() || self.is_selecting();
        if self.normal || !ready || !self.waiting.is_empty() {
            return;
        }
        self.return_to_prompt();
        self.watch_place("CursorMoved", out);
        self.watch_text("TextChanged", out);
    }
    /// Tell of a menu with other matches, or with another one selected.
    fn watch_completion(&mut self, out: &mut dyn io::Write) {
        if !self.editor.awaits("CompleteChanged") {
            return;
        }
        let now = self.listed();
        if self.watch.menu == now || now.is_none() {
            self.watch.menu = now;
            return;
        }
        self.watch.menu = now;
        // Where it is on the screen is known once it is drawn.
        let (rows, cols) = self.screen;
        if rows > 0 {
            self.frame(rows, cols);
        }
        self.tell_all(Editor::run_completion, out);
    }
    fn watch_place(&mut self, event: &'static str, out: &mut dyn io::Write) {
        if !self.editor.awaits(event) {
            return;
        }
        let place = (self.windows.current, self.editor.number(), self.pos);
        if self.watch.place.replace(place) != Some(place) {
            self.fire(event, out);
            let place = (self.windows.current, self.editor.number(), self.pos);
            self.watch.place = Some(place);
        }
    }
    fn watch_text(&mut self, event: &'static str, out: &mut dyn io::Write) {
        let number = self.editor.number();
        let version = self.editor.buffer.revision();
        // Another text is no change of this one.
        if self.watch.text.is_none_or(|text| text.0 != number) {
            self.watch.text = Some((number, version));
        }
        if self.watch.text == Some((number, version)) || !self.editor.awaits(event) {
            return;
        }
        self.fire(event, out);
        self.watch.text = Some((self.editor.number(), self.editor.buffer.revision()));
    }
    /// Tell that the mode is another one.
    pub(crate) fn watch_mode(&mut self, out: &mut dyn io::Write) {
        let new = self.mode_name();
        let old = std::mem::replace(&mut self.watch.mode, new);
        let old = if old.is_empty() { "n" } else { old };
        if old != new && self.editor.awaits("ModeChanged") {
            self.tell_all(|editor, out| editor.run_mode(old, new, out), out);
        }
    }

    /// Tell what became of the command line with the last key.
    fn watch_prompt(&mut self, out: &mut dyn io::Write) {
        let now = |vi: &Self| {
            let kind = vi.asking.filter(|kind| *kind != TEXT)?;
            let at = vi.prompt.before_cursor().len();
            Some((kind, vi.prompt.line().to_vec(), at))
        };
        let Some((kind, line, col)) = now(self) else {
            self.watch.prompt = None;
            return;
        };
        let events = [
            "CmdlineEnter",
            "CmdlineChanged",
            "CursorMovedC",
            "CmdlineLeave",
        ];
        if !events.iter().any(|event| self.editor.awaits(event)) {
            self.watch.prompt = now(self);
            return;
        }
        let before = self.watch.prompt.take().filter(|before| before.0 == kind);
        if before.is_none() {
            // Measured: the lines of a count or a selection are typed for one, after the start.
            if !line.is_empty() {
                self.prompt.start(Vec::new(), 0);
            }
            if matches!(self.watch.mode, "v" | "V" | "\x16") {
                self.asking = None;
                self.watch_mode(out);
                self.asking = Some(kind);
            }
            self.fire_prompt("CmdlineEnter", kind, out);
            self.watch_mode(out);
            if !line.is_empty() {
                for end in 1..line.len() {
                    self.prompt.start(line[..end].to_vec(), end);
                    self.fire_prompt("CmdlineChanged", kind, out);
                    self.fire_prompt("CursorMovedC", kind, out);
                }
                self.prompt.start(line.clone(), col);
            }
        }
        let (_, old, at) = before.unwrap_or((kind, Vec::new(), 0));
        if line != old {
            self.fire_prompt("CmdlineChanged", kind, out);
        }
        if at != self.prompt.before_cursor().len() {
            self.fire_prompt("CursorMovedC", kind, out);
        }
        self.watch.prompt = now(self);
    }
    /// The command line ends, with the line that runs, if there is one.
    pub(crate) fn leave_prompt(&mut self, kind: u8, line: Option<&[u8]>, out: &mut dyn io::Write) {
        self.watch.prompt = None;
        if kind == TEXT || !self.editor.awaits("CmdlineLeave") {
            return;
        }
        let Some(line) = line else {
            // Measured: there is no line any more where nothing runs.
            (self.drawing, self.asking) = (Some("c"), None);
            self.fire_prompt("CmdlineLeave", kind, out);
            (self.drawing, self.asking) = (None, Some(kind));
            return;
        };
        self.prompt.start(line.to_vec(), line.len());
        self.fire_prompt("CmdlineLeave", kind, out);
        self.prompt.drop_line();
    }
    /// The line goes on that was there before an expression.
    pub(crate) fn return_prompt(&mut self) {
        let at = self.prompt.before_cursor().len();
        let line = self.prompt.line().to_vec();
        self.watch.prompt = self.asking.map(|kind| (kind, line, at));
    }
    pub(crate) fn fire_prompt(&mut self, event: &'static str, kind: u8, out: &mut dyn io::Write) {
        if !self.editor.awaits(event) {
            return;
        }
        self.tell_all(|editor, out| editor.run_prompt(event, kind, out), out);
        self.take_prompt();
    }
    /// Take the command line that a function made of the one that is typed.
    pub(crate) fn take_prompt(&mut self) -> bool {
        let taken = std::mem::take(&mut self.editor.retyped) && self.asking.is_some();
        if let Some((_, line, at)) = self.editor.typing.clone().filter(|_| taken) {
            self.prompt.start(line, at);
        }
        taken
    }

    /// No more keys wait. Returns whether commands ran.
    pub(crate) fn watch_rest(&mut self, out: &mut dyn io::Write) -> bool {
        let events = [
            "CursorMovedI",
            "TextChangedI",
            "TextChangedP",
            "WinScrolled",
            "WinResized",
            "SafeState",
        ];
        if !events.iter().any(|event| self.editor.awaits(event)) {
            return false;
        }
        let plain = !self.is_taking_a_character() && self.waiting.is_empty();
        if self.inserting && plain && self.asking.is_none() {
            if self.insertion.completion.is_some() {
                self.watch_text("TextChangedP", out);
            } else {
                self.watch_place("CursorMovedI", out);
                self.watch_text("TextChangedI", out);
            }
        }
        self.watch_windows(out);
        let completes = self.insertion.completion.is_some() || self.prompt.listing.is_some();
        let pending =
            !self.idle() && !self.is_selecting() && !self.inserting && self.asking.is_none();
        if plain && !pending && !completes && !std::mem::replace(&mut self.watch.safe, true) {
            self.fire("SafeState", out);
        }
        true
    }
    /// Tell which windows have another size, or show another part of their text.
    fn watch_windows(&mut self, out: &mut dyn io::Write) {
        if !self.editor.awaits("WinScrolled") && !self.editor.awaits("WinResized") {
            self.watch.windows = None;
            return;
        }
        let page = self.windows.page + 1;
        let shapes = self.describe();
        let shapes = shapes.iter().filter(|shape| shape.page == page);
        let now: Vec<_> = shapes
            .map(|shape| {
                let sizes = [shape.width, shape.height, shape.top, shape.left, shape.skip];
                (shape.id, sizes.map(|size| size as i64))
            })
            .collect();
        // Vim's reference manual, WinScrolled: nothing comes for what was there at first.
        let known = self.watch.windows.is_some();
        let windows = self.watch.windows.get_or_insert_default();
        let mut changes = Vec::new();
        for (id, sizes) in now {
            let old = windows.insert(id, sizes).unwrap_or_default();
            let mut by = sizes;
            by.iter_mut().zip(old).for_each(|(new, old)| *new -= old);
            if known && by != [0; 5] {
                changes.push((id, by));
            }
        }
        let resized = changes.iter().filter(|(_, by)| by[..2] != [0, 0]);
        let resized: Vec<_> = resized.copied().collect();
        for (event, list) in [("WinResized", resized), ("WinScrolled", changes)] {
            if !list.is_empty() && self.editor.awaits(event) {
                self.tell_all(|editor, out| editor.run_scrolls(event, &list, out), out);
            }
        }
    }

    /// A key came.
    pub(crate) fn touched(&mut self) {
        self.watch.key = Some(Instant::now());
        (self.watch.held, self.watch.safe) = (false, false);
    }
    pub(crate) fn since_key(&self) -> Duration {
        self.watch.key.map_or(Duration::ZERO, |key| key.elapsed())
    }
    /// The event for a time without a key, if there is one now.
    fn holds(&self) -> Option<&'static str> {
        let still = self.waiting.is_empty() && !self.watch.held && self.recording.is_none();
        let event = match () {
            () if !still || self.is_taking_a_character() || self.asking.is_some() => return None,
            () if self.idle() => "CursorHold",
            () if self.inserting && self.insertion.completion.is_none() => "CursorHoldI",
            () => return None,
        };
        Some(event).filter(|event| self.editor.awaits(event))
    }
    /// How long it is until something is to be done without a key.
    pub(crate) fn due(&self) -> Option<Duration> {
        let hold = self.holds().map(|_| {
            let time = Duration::from_millis(self.editor.num("updatetime") as u64);
            time.saturating_sub(self.since_key())
        });
        let timer = self.editor.next_timer();
        hold.into_iter().chain(timer).min()
    }
    /// Let the functions run that want to know what came from programs. Returns whether some did.
    pub(crate) fn pass_jobs(&mut self, out: &mut dyn io::Write) -> bool {
        let mut ran = false;
        self.tell_all(
            |editor, out| {
                ran = editor.run_jobs(out);
                Ok(())
            },
            out,
        );
        if ran {
            self.take_prompt();
            self.type_waiting(out);
            self.watch_key(out);
        }
        ran
    }
    /// Do that. Returns whether there was something.
    pub(crate) fn pass_time(&mut self, out: &mut dyn io::Write) -> bool {
        if self.due().is_none_or(|due| !due.is_zero()) {
            return false;
        }
        // The event does not wait for a timer that is always due.
        let holds = self
            .holds()
            .filter(|_| self.since_key().as_millis() >= self.editor.num("updatetime") as u128);
        if self.editor.next_timer().is_some_and(|due| due.is_zero()) {
            self.tell_all(
                |editor, out| {
                    editor.run_timers(out);
                    Ok(())
                },
                out,
            );
            self.take_prompt();
        }
        if let Some(event) = holds.filter(|event| self.holds() == Some(event)) {
            self.watch.held = true;
            self.watch.safe = false;
            self.fire(event, out);
        }
        // The keys of feedkeys() come right after the timer that called it.
        self.type_waiting(out);
        self.watch_key(out);
        true
    }
}
