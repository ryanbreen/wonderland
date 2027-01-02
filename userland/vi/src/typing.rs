//! How keys come in: as they are typed, from a mapping, from a register, or from :normal.
use crate::ahead::End;
use crate::console::ESCAPE as ESCAPE_WAIT;
use crate::display::part_of;
use crate::edit::{word, Cut, Look, Result, Visual, ESCAPE, HELP, MAX_COUNT};
use crate::motion::Pos;
use crate::mouse;
use crate::scripted::{COMMAND, PLUG, SCRIPT};
use crate::select::Select;
use bu_bytes::ByteSlice;
use bu_lines::colors::Part;
use bu_lines::{Editor, Typist, WindowCommand};
use bu_screen::Key;
use std::{any::Any, io, time::Duration};

impl Visual {
    /// Take a key as it is typed: record it for a macro, and look for a mapping.
    pub fn key(&mut self, key: Key, out: &mut dyn io::Write) {
        if self.expansion == 0 {
            self.editor.aborted = false;
        }
        if self.expansion == self.typed_at {
            if let Some((_, keys)) = &mut self.recording {
                encode(&key, keys);
            }
        }
        if self.expansion > 0 {
            self.show_next_menu();
            self.feed(key, out);
            self.fire_mode(out);
            self.watch_key(out);
            return;
        }
        (self.said, self.typed, self.noted) = (false, false, false);
        if let Some(view) = self.previewed.take() {
            (self.top, self.skip) = view;
        }
        let before = self.look();
        // Measured: what the commands for the start and the end of insert mode change is a part
        // of what is typed.
        let events = ["InsertEnter", "InsertLeave", "InsertLeavePre"];
        self.choosing = false;
        let holds =
            events.iter().any(|event| self.editor.awaits(event)) && !self.editor.buffer.hold(true);
        self.feed(key, out);
        self.type_waiting(out);
        self.fire_mode(out);
        self.watch_key(out);
        if holds {
            self.editor.buffer.hold(false);
            if !self.inserting {
                self.editor.buffer.finish();
            }
        }
        let shows_mode = self.anchor.is_some() || self.recording.is_some();
        if self.typed && shows_mode && matches!(self.message.first(), Some(b'/' | b'?'))
        {
            // Measured: the mode takes the place of the pattern.
            self.unsay();
        }
        self.settle_folds();
        self.settle_message(before);
    }

    fn look(&self) -> Look {
        let bottom = self.bottom();
        Look {
            mode: self.mode(),
            asking: self.asking,
            window: (self.windows.current, self.height, self.cols),
            made: self.editor.buffer.made(),
            windows: self.windows.count(),
            page: self.windows.page,
            below: self.message_rows(),
            top: self.top,
            skip: self.skip,
            first: self.editor.buffer.line_id(self.top),
            end: self.end(),
            folds: self.editor.folds_version(),
            after: self.end().saturating_sub(self.last_shown()),
            rows: self.between(self.top, bottom + 1),
        }
    }

    /// Clear the message line where the screen would lose it: when the mode that it shows
    /// is another, when the text below gets higher or lower, and when all of it moves up or
    /// down.
    fn settle_message(&mut self, before: Look) {
        self.follow(self.pos);
        let window = (self.windows.current, self.height, self.cols);
        if before.below != self.message_rows() && (!self.said || self.typed) {
            self.message.clear();
        }
        if before.windows != self.windows.count() || before.page != self.windows.page {
            return;
        }
        if before.window != window && self.windows.are_many() {
            if before.window.0 == window.0 {
                return;
            }
            // Another window has the cursor, which may have to scroll for it.
            if !self.said && self.top != self.windows.entered {
                self.message.clear();
            }
            return;
        }
        let last = self.end().checked_sub(before.after);
        let rows = last.map(|last| self.between(before.top, last + 1));
        let at_end = before.after == 0
            && before.made != self.editor.buffer.made()
            && self.editor.buffer.ends_changed();
        // Folds that open or close move the lines below, but the message stays.
        let folded = before.folds != self.editor.folds_version();
        // With rows for messages of their own, a mode does not take their place.
        let mode = self.mode();
        let enters = before.mode.is_empty() && self.message_rows() > 1;
        let same = (before.mode == mode || enters)
            && before.asking == self.asking
            && (rows == Some(before.rows)
                || folded
                || at_end
                || self.pushed(before.top, before.first, before.end));
        // Measured: how far it can move, which is less for the way up.
        let height = self.height as isize;
        let moved = self.rows_since(before.top) + self.skip as isize - before.skip as isize;
        let scrolled = moved != 0 && !folded && (3 - height..height).contains(&moved);
        // Measured: what :r says of a file goes when the lines below it move on the screen, but not
        // when all of them do.
        let named = self.message.starts_with(b"\"");
        let read = self.cut == Cut::Middle && self.said && named && {
            let new = self.end().saturating_sub(before.end);
            let above = self.pos.row.saturating_sub(1);
            let room = (before.top + self.height).saturating_sub(above + 1);
            let moves = (1..room.saturating_sub(1)).contains(&new);
            self.top != before.top || moves && (1..before.end).contains(&above)
        };
        // What a filter says goes when lines below its output move, if they stay in sight.
        let filtered = self.message.ends_with(b" filtered") && self.said && {
            let below = self.editor.buffer.marked(b']').map_or(0, |mark| mark.0) + 1;
            let shown = below <= self.end() && below < self.top + self.height;
            self.end() != before.end && before.top <= self.pos.row && shown
        };
        // Measured: in insert mode and while a macro is recorded, the next key brings that back.
        let complete = self.anchor.is_some()
            && (self.is_between_keys() || part_of(&self.message) == Some(Part::ErrorMsg));
        let named = self.inserting || self.recording.is_some() || complete;
        let named = !self.said && named && !self.noted;
        let gone = read || filtered || named;
        if !self.said && (!same || scrolled)
            || self.typed && scrolled && self.counted.is_empty()
            || gone
        {
            self.message.clear();
        }
    }

    /// Whether all lines that are new since some time came in front of the line that was at
    /// the top of the screen. Measured: the message line stays then.
    pub(crate) fn pushed(&self, top: usize, first: Option<u64>, lines: usize) -> bool {
        // Where that line has to be then, so that a long text is not searched for it.
        let new = self.end().saturating_sub(lines);
        self.top == top
            && new > 0
            && first.is_some()
            && self.editor.buffer.line_id(top + new) == first
    }

    /// The mode whose mappings a key has now, if any.
    fn map_mode(&self) -> Option<u8> {
        // Vim's reference manual, :noremap: <Plug> is applied even if remapping is disallowed.
        let always = self.waiting.first() == Some(&PLUG);
        if !always && (self.literal || self.expansion > 0 && !self.editor.flag("remap")) {
            return None;
        }
        let asks =
            self.editor.question().is_some() || self.editor.picks() || self.editor.pulled.is_some();
        let filtered = self.editor.has_filters() == Some(false);
        if asks || filtered {
            return None;
        }
        if self.is_taking_a_character() {
            return (self.takes_text() && self.speaks()).then_some(b'l');
        }
        Some(match () {
            () if self.inserting && self.editor.flag("paste") => return None,
            () if self.inserting => b'i',
            () if self.asking.is_some() => b'c',
            () if self.is_replacing_selection() => b's',
            () if self.anchor.is_some() => b'x',
            () if self.is_operating() => b'o',
            () if self.has_program() => b't',
            () => b'n',
        })
    }

    /// Whether the next key is the character for f, F, t, T, r, or gr. Vim's reference manual,
    /// language-mapping: that is text.
    fn takes_text(&self) -> bool {
        let takes = self.prefix.is_some_and(|prefix| TEXTS.contains(&prefix));
        takes && self.awaited.is_none() && self.partial.is_empty() && !self.prompt.quoting()
    }
    /// Whether the mappings of a language are for the next key. Measured: only for what the user
    /// types, or feedkeys() with t.
    fn speaks(&self) -> bool {
        if self.expansion != self.typed_at || self.literal {
            return false;
        }
        match self.asking {
            Some(b'/' | b'?') => self.editor.types_language(true),
            Some(_) => self.prompt.language,
            None if self.inserting && self.editor.flag("paste") => false,
            None => (self.inserting || self.takes_text()) && self.editor.types_language(false),
        }
    }
    /// Whether langmap is for the next key: a command, or the name of a register or a mark.
    fn is_spelled(&self) -> bool {
        if !self.editor.has_letters(self.expansion != self.typed_at) {
            return false;
        }
        let asks = self.editor.question().is_some() || self.editor.picks();
        if asks || self.asking.is_some() || self.commanding.is_some() || self.has_program() {
            return false;
        }
        match self.inserting {
            true => self.insertion.names_register(),
            false => self.awaited.is_none() && !self.takes_text(),
        }
    }

    pub(crate) fn feed(&mut self, key: Key, out: &mut dyn io::Write) {
        if self.asking.is_none() {
            self.prompt.language = false;
        }
        let Key::Byte(b) = key else {
            return self.feed_key(key, out);
        };
        if self.spelled.is_empty() && !self.is_spelled() {
            return self.feed_key(key, out);
        }
        self.spelled.push(b);
        if self.spelled.len() < crate::edit::length(self.spelled[0]) {
            return;
        }
        let spelled = std::mem::take(&mut self.spelled);
        let keys = self.editor.letter(&spelled).map(<[u8]>::to_vec);
        for b in keys.unwrap_or(spelled) {
            self.feed_key(Key::Byte(b), out);
        }
    }
    fn feed_key(&mut self, key: Key, out: &mut dyn io::Write) {
        self.editor.buffer.work_near(self.pos.row, self.pos.col);
        let mut bytes = Vec::new();
        encode(&key, &mut bytes);
        if matches!(key, Key::Paste(_)) || bytes.is_empty() {
            self.settle(true, out);
            self.raw_key(key, out);
            return;
        }
        let plain = !self.literal && !self.is_taking_a_character() && self.asking.is_none();
        if plain && self.waiting.is_empty() && self.editor.is_paste_key(&bytes) {
            self.editor.turn_paste();
            return;
        }
        if self.map_mode().is_none() && self.waiting.is_empty() && key != PLUG {
            self.raw_key(key, out);
            return;
        }
        self.waiting.push(key);
        self.settle(false, out);
    }

    /// How long to wait for the next key: until it comes, unless the keys so far can be a
    /// mapping whose rest may not come.
    pub fn patience(&self) -> Duration {
        if self.waiting.is_empty() && self.matched {
            // The cursor comes back from the match: Vim's reference manual, matchtime.
            return Duration::from_millis(self.editor.num("matchtime") as u64 * 100);
        }
        if self.waiting.is_empty() || !self.editor.flag("timeout") {
            return Duration::MAX;
        }
        Duration::from_millis(self.editor.num("timeoutlen") as u64)
    }

    /// How long an Escape waits for the rest of the bytes that some keys send: Vim's
    /// reference manual, ttimeoutlen. Below 0 it is what it is at first.
    pub fn key_patience(&self) -> Duration {
        let long = self.editor.num("ttimeoutlen") as isize;
        match u64::try_from(long) {
            Ok(_) if !self.editor.flag("ttimeout") && !self.editor.flag("timeout") => Duration::MAX,
            Ok(long) => Duration::from_millis(long),
            Err(_) => ESCAPE_WAIT,
        }
    }

    /// Give up on a longer mapping, after some time without a key.
    pub fn give_up(&mut self, out: &mut dyn io::Write) {
        if self.expansion > 0 {
            self.settle(true, out);
            return;
        }
        (self.said, self.typed, self.noted) = (false, false, false);
        let before = self.look();
        self.settle(true, out);
        self.type_waiting(out);
        self.fire_mode(out);
        self.watch_key(out);
        self.settle_folds();
        self.settle_message(before);
    }

    /// Run the commands for an event in the text of this window.
    pub(crate) fn fire(&mut self, event: &str, out: &mut dyn io::Write) {
        if !self.editor.awaits(event) {
            return;
        }
        let name = self.editor.name_of(self.editor.number());
        let name = name.unwrap_or_default().to_vec();
        let result = self.run_unseen(|editor| editor.fire(event, &name, out));
        // What they threw is for the command that led here.
        if let Err(error) = result.or_else(|error| self.editor.keep_thrown(error)) {
            self.fail(error);
        }
    }
    /// Run the commands for the start or the end of insert mode, also where a mapping or :normal
    /// typed the keys for it.
    pub(crate) fn fire_mode(&mut self, out: &mut dyn io::Write) {
        if std::mem::replace(&mut self.fired, self.inserting) == self.inserting {
            return;
        }
        if !self.inserting {
            self.watch_mode(out);
            return self.fire("InsertLeave", out);
        }
        self.editor.completed(None);
        self.editor.insert_kind = match self.mode_name() {
            mode if mode.starts_with("Rv") => "v",
            mode if mode.starts_with('R') => "r",
            _ => "i",
        };
        if !self.editor.awaits("InsertEnter") {
            return;
        }
        // Measured: insert mode starts after the commands. Vim's reference manual, InsertEnter:
        // the cursor comes back to its place.
        let (place, version) = (self.keep_spot(self.pos), self.editor.buffer.revision());
        let (kept, start) = (self.keep_places(), self.pos);
        let insertion = std::mem::take(&mut self.insertion);
        self.inserting = false;
        self.fired = false;
        self.fire("InsertEnter", out);
        self.insertion = insertion;
        (self.inserting, self.fired) = (true, true);
        self.pos = self.find_spot(place);
        self.find_places(&kept);
        if self.pos != start || self.editor.buffer.revision() != version {
            self.insertion.moved_to(self.pos);
        }
    }

    /// Use the keys that wait, as far as it is clear what they are.
    fn settle(&mut self, now: bool, out: &mut dyn io::Write) {
        if self.waiting.is_empty() {
            return;
        }
        let mut bytes = Vec::new();
        for key in &self.waiting {
            encode(key, &mut bytes);
        }
        // Vim's reference manual, ins-completion: a key that goes on with a completion is not
        // mapped.
        let own = self.inserting && self.is_for_completion(&self.waiting[0]);
        let (longer, found) = match self.map_mode().filter(|_| !own) {
            Some(mode) => self.editor.mapping(mode, self.speaks(), &bytes),
            None => (false, None),
        };
        if longer && !now {
            return;
        }
        let mut keys = std::mem::take(&mut self.waiting).into_iter();
        let asked = self.editor.asked;
        if let Some((taken, mapping)) = found {
            let mut length = 0;
            let mut rest = Vec::new();
            for key in keys {
                if length < taken {
                    let mut one = Vec::new();
                    encode(&key, &mut one);
                    length += one.len();
                } else {
                    rest.push(key);
                }
            }
            let rest = self.coming.open(rest, End::Others);
            // Vim's reference manual, recursive_mapping: when the new keys start with the
            // old ones, the first is not mapped again.
            let skip = mapping.keys.starts_with(&bytes[..taken]);
            let silent = self.silent;
            self.silent |= mapping.silent;
            let as_visual = self.is_replacing_selection()
                && self.editor.maps_together(b'x', &bytes[..taken], &mapping);
            let once = self.select == Select::Once(self.expansion);
            let before = (self.selected_in(), self.reselects);
            if as_visual {
                (self.select, self.reselects) = (Select::No, true);
            }
            let keys = self.keys_of(&mapping, out);
            // A key that the expression itself typed is mapped where it can be.
            let skip = skip && !mapping.expression;
            self.local = mapping.local;
            self.expand(&keys, 1, mapping.again || mapping.local, skip, out);
            self.silent = silent;
            if as_visual {
                self.select_after_mapping(before.0);
                self.reselects = before.1;
            }
            if once && self.select == Select::Once(self.expansion) {
                self.naming = false;
            }
            self.settle_selecting();
            if !self.failed {
                self.feed_all(rest, asked, out);
            }
            self.coming.close(rest);
            return;
        }
        let Some(key) = keys.next() else {
            return;
        };
        let rest = self.coming.open(keys.collect(), End::Others);
        self.raw_key(key, out);
        self.feed_all(rest, asked, out);
        self.coming.close(rest);
    }

    /// Type keys, until there was a question about a file since `asked`.
    fn feed_all(&mut self, keys: usize, asked: usize, out: &mut dyn io::Write) {
        while let Some(key) = self.coming.next(keys) {
            if self.editor.asked != asked {
                return;
            }
            self.feed(key, out);
        }
    }

    /// End the keys of :normal: a command that is not complete ends as if by Escape.
    fn end_keys(&mut self, out: &mut dyn io::Write) {
        self.expansion += 1;
        self.give_up(out);
        self.expansion -= 1;
        if self.asking.is_some() {
            // Measured: a command line that is given up empties the message line.
            self.unsay();
        }
        // A selection is not a part of a command, and stays.
        while !(self.idle() || self.is_selecting()) && !self.editor.done() {
            self.raw_key(Key::Escape, out);
        }
        // One that fails ends the keys of its line, and the next line goes on.
        self.failed = false;
    }

    /// The keys that come next count as typed by the user, or not. Returns what was so.
    fn type_as_typed(&mut self, typed: bool) -> usize {
        let at = if typed {
            self.expansion + 1
        } else {
            usize::MAX
        };
        std::mem::replace(&mut self.typed_at, at)
    }
    /// Type the keys of feedkeys() or of a menu.
    pub(crate) fn type_fed(&mut self, feed: bu_lines::Feed, out: &mut dyn io::Write) {
        if !feed.before.is_empty() {
            self.expand(&feed.before, 1, false, false, out);
        }
        let silent = self.silent;
        self.silent |= feed.silent;
        self.local = feed.local;
        let typed_at = self.type_as_typed(feed.typed);
        self.expand(&feed.keys, 1, feed.mapped, false, out);
        self.typed_at = typed_at;
        self.silent = silent;
    }

    /// Type the keys of a mapping or a register, until one of them fails. The first is
    /// itself with `skip`.
    pub(crate) fn expand(
        &mut self,
        bytes: &[u8],
        count: usize,
        mapped: bool,
        skip: bool,
        out: &mut dyn io::Write,
    ) {
        // Local recursion and work bounds for user-defined mappings.
        if self.expansion >= 32 || bytes.len().saturating_mul(count) > MAX_COUNT {
            self.fail("Recursive or oversized mapping");
            return;
        }
        let local = std::mem::take(&mut self.local);
        let literal = std::mem::replace(&mut self.literal, !mapped);
        // Vim's help, undo-blocks: one undo takes back what one typed command did, however
        // many changes the command made.
        let typed = self.expansion == 0 && !self.editor.buffer.is_held();
        if typed {
            self.editor.buffer.hold(true);
            self.splits = self.inserting;
        }
        self.expansion += 1;
        // Measured: a question about a file ends the keys, whatever its answer is.
        let asked = self.editor.asked;
        let keys = self.coming.open(Vec::new(), End::Others);
        'expand: for _ in 0..count {
            if bu_lines::interrupted() {
                self.fail("Interrupted");
                break;
            }
            self.coming.close(keys);
            self.coming.open(decode_all(bytes), End::Others);
            let mut first = true;
            while let Some(key) = self.coming.next(keys) {
                let other = local && self.waiting.is_empty() && key != SCRIPT;
                self.literal = !mapped || std::mem::take(&mut first) && skip || other;
                self.key(key, out);
                while self
                    .editor
                    .keys_to_type
                    .first()
                    .is_some_and(|keys| keys.first)
                    && !self.failed
                {
                    // Vim's reference manual, feedkeys(): these come before the rest.
                    let feed = self.editor.keys_to_type.remove(0);
                    self.type_fed(feed, out);
                }
                if self.failed && self.expansion == self.typed_at && self.editor.asked == asked {
                    // Measured: what the user typed goes on after a command that fails.
                    self.failed = false;
                }
                // Measured: here a selection takes closed folds at each key, not under :normal.
                if !self.normal {
                    self.settle_folds();
                }
                if self.editor.done() || self.failed || self.editor.asked != asked {
                    break 'expand;
                }
            }
        }
        self.coming.close(keys);
        self.end_command_key();
        self.expansion -= 1;
        self.literal = literal;
        if typed {
            self.splits = false;
            self.editor.buffer.hold(false);
            if !self.inserting {
                self.editor.buffer.finish();
            }
        }
    }
}

/// Whether a mode is the one of commands, with a selection or without.
fn rests(mode: &str) -> bool {
    mode == "n" || matches!(mode.as_bytes(), [b'v' | b'V' | 22 | b's' | b'S' | 19])
}

/// The commands that take a character of the text: f, F, t, T, r, and gr.
const TEXTS: &[u8] = b"rfFtT\xf2";

impl Typist for Visual {
    fn type_keys(
        &mut self,
        editor: &mut Editor,
        keys: &[u8],
        start: bool,
        mapped: bool,
        out: &mut dyn io::Write,
    ) {
        self.editor.swap(editor);
        // A menu that is open has no use for these keys.
        let menu = self.editor.hold_menu();
        let row = self.editor.buffer.current().max(1);
        let col = if start { 0 } else { self.editor.cursor };
        if (row, col) != (self.pos.row, self.pos.col) {
            self.goal = None;
        }
        // A command since the last keys can have left a shorter line.
        let kept = self.keep_places();
        self.find_places(&kept);
        if std::mem::take(&mut self.editor.unselected) {
            self.unselect();
        }
        self.pos = self.clamp(Pos::new(row, col), self.anchor.is_some());
        // Measured: a timer or a mapping with <Cmd> types these for a command of their own, and what
        // the user was typing goes on after them.
        let held = self.is_within().then(|| self.hold_mode(false));
        let (start, version) = (self.pos, self.editor.buffer.revision());
        let typed = std::mem::take(&mut self.keys);
        let waiting = std::mem::take(&mut self.waiting);
        let normal = std::mem::replace(&mut self.normal, true);
        // What a function types while the dot repeats its call is no part of that.
        let again = std::mem::take(&mut self.repeating);
        let said = std::mem::take(&mut self.said);
        self.failed = false;
        self.local = std::mem::take(&mut self.editor.own_keys);
        let end = self.coming.open(Vec::new(), End::Escape);
        let as_typed = std::mem::take(&mut self.editor.fed_as_typed);
        let typed_at = self.type_as_typed(as_typed);
        self.start_bound();
        self.expand(keys, 1, mapped, false, out);
        self.coming.close(end);
        self.move_bound();
        let silent = !self.said || self.failed;
        self.end_keys(out);
        self.typed_at = typed_at;
        self.fire_mode(out);
        let echoed = matches!(self.message.first(), None | Some(b'/' | b'?' | b':' | b'"'));
        if !silent && (!echoed || self.found) {
            let note = String::from_utf8_lossy(&self.message).into_owned();
            self.editor.note_keys(note);
        }
        self.said |= said;
        (self.normal, self.repeating) = (normal, again);
        if let Some(held) = held {
            self.resume_mode(held, false);
            if self.pos != start || self.editor.buffer.revision() != version {
                self.insertion.moved_to(self.pos);
            }
            self.find_places(&kept);
        }
        self.keys = typed;
        self.waiting = waiting;
        self.locate();
        let mode = self.editor.mode;
        self.inform();
        if !(rests(mode) && rests(self.editor.mode)) {
            self.editor.mode = mode;
        }
        if let Some(menu) = menu {
            self.editor.return_menu(menu);
        }
        self.editor.swap(editor);
    }

    fn window(
        &mut self,
        editor: &mut Editor,
        command: WindowCommand,
        out: &mut dyn io::Write,
    ) -> Result<bool> {
        self.serve(editor, command, out)
    }

    fn lend_change(&mut self) -> Box<dyn Any> {
        self.kept_change()
    }
    fn take_change(&mut self, change: Box<dyn Any>) {
        self.put_change(change);
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

impl Visual {
    /// Run a command line, or what is left of one. The editor owns the rest of the screen's
    /// state meanwhile, for :normal.
    pub(crate) fn run_command(
        &mut self,
        run: impl FnOnce(&mut Editor) -> Result<()>,
    ) -> Result<()> {
        self.inform();
        let kept = self.keep_places();
        let mut own = std::mem::take(self);
        let mut editor = std::mem::take(&mut own.editor);
        stay(&mut editor);
        // Only the line that opened a menu waits for it.
        editor.popping = false;
        editor.coming = Some(own.coming.clone());
        editor.typist = Some(Box::new(own));
        let result = run(&mut editor);
        let own = editor.typist.take().map(Typist::into_any);
        if let Some(Ok(own)) = own.map(|own| own.downcast::<Visual>()) {
            *self = *own;
        }
        self.editor = editor;
        if std::mem::take(&mut self.editor.unselected) {
            self.unselect();
        }
        // The commands of an event are no command line, which would do this itself.
        self.editor.settle_text();
        let answers = std::mem::take(&mut self.editor.answers);
        if let Some((_, keys)) = &mut self.recording {
            keys.extend(answers);
        }
        self.find_places(&kept);
        result
    }

    /// Read command lines without the screen, whose windows wait.
    pub(crate) fn line_session(&mut self, initial: &[Vec<u8>]) -> u8 {
        let mut status = 1;
        let _ = self.run_command(|editor| {
            status = editor.session(None, initial);
            Ok(())
        });
        status
    }

    /// Put what the word before the cursor is short for on the command line.
    pub(crate) fn abbreviate_command(&mut self) {
        let before = self.prompt.before_cursor();
        let letters = before.iter().rev().take_while(|&&b| word(b)).count();
        let name = before[before.len() - letters..].to_vec();
        let Some(mapping) = self.editor.abbreviation(true, &name) else {
            return;
        };
        let start = before.len() - letters;
        let keys = self.keys_of(&mapping, &mut io::sink());
        self.prompt.erase(start);
        self.prompt.insert(&keys);
    }

    /// What a mapping or an abbreviation types. With <expr> that is the value of an expression.
    pub(crate) fn keys_of(
        &mut self,
        mapping: &bu_lines::Mapping,
        out: &mut dyn io::Write,
    ) -> Vec<u8> {
        if !mapping.expression {
            return mapping.keys.clone();
        }
        self.note_count();
        let place = self.keep_spot(self.pos);
        let mut keys = Vec::new();
        let result = self.run_unseen(|editor| {
            keys = editor.keys_of(mapping, out)?;
            Ok(())
        });
        // Vim's reference manual, :map-expression: the cursor comes back to its place.
        self.pos = self.clamp(self.find_spot(place), self.may_pass());
        if let Err(error) = result.or_else(|error| self.editor.keep_thrown(error)) {
            self.complain(error);
        }
        keys
    }

    /// The cursor's place after a command moved to a line.
    pub(crate) fn go(&mut self, (row, col): (usize, Option<usize>)) {
        let there = row.clamp(1, self.end());
        let col = col.filter(|_| there == row);
        let col = match col {
            Some(col) => col,
            None => self.landing(there),
        };
        self.pos = Pos::new(there, col);
        self.goal = None;
    }
}

/// Take no place from the command before: the cursor stays unless the next one moves it.
pub(crate) fn stay(editor: &mut Editor) {
    (editor.typed, editor.moved, editor.jumped) = (false, false, false);
    (editor.went, editor.loaded) = (None, false);
}

/// A special key in a recorded macro, and in a mapping (bu_lines::SPECIAL).
const SPECIAL: &[(Key, &[u8; 2])] = &[
    (Key::Up, b"ku"),
    (Key::Down, b"kd"),
    (Key::Left, b"kl"),
    (Key::Right, b"kr"),
    (Key::Home, b"kh"),
    (Key::End, b"@7"),
    (Key::Delete, b"kD"),
    (Key::Insert, b"kI"),
    (Key::PageUp, b"kP"),
    (Key::PageDown, b"kN"),
    (Key::Backspace, b"kb"),
    (HELP, b"%1"),
    (Key::Function(1), b"k1"),
    (Key::Function(2), b"k2"),
    (Key::Function(3), b"k3"),
    (Key::Function(4), b"k4"),
    (Key::Function(5), b"k5"),
    (Key::Function(6), b"k6"),
    (Key::Function(7), b"k7"),
    (Key::Function(8), b"k8"),
    (Key::Function(9), b"k9"),
    (Key::Function(10), b"k;"),
    (Key::Function(11), b"F1"),
    (Key::Function(12), b"F2"),
    (PLUG, b"\xfdS"),
    (SCRIPT, b"\xfdR"),
    (COMMAND, b"\xfdC"),
];
const PASTE: &[u8] = b"\x80PS";
const PASTED: &[u8] = b"\x80PE";
const SHIFT_TAB: &[u8] = b"\x80kB";

/// The key that one with modifiers stands for, if another one does the same. Alt adds nothing.
/// Vim's reference manual, <S-Up>, <S-Right>, <C-Right>, <C-Home>, and their relatives.
pub(crate) fn meaning(key: Key) -> Key {
    let Key::Modified(base, bits) = key else {
        return key;
    };
    let (shift, ctrl) = (bits & 1 != 0, bits & 4 != 0);
    match *base {
        Key::Up if shift && !ctrl => Key::PageUp,
        Key::Down if shift && !ctrl => Key::PageDown,
        Key::Up | Key::Down | Key::Insert | Key::Delete if !shift => *base,
        Key::PageUp | Key::PageDown | Key::Home | Key::End if !ctrl => *base,
        Key::Left | Key::Right if !shift && !ctrl => *base,
        Key::Enter | Key::Backspace | Key::Escape => *base,
        _ => Key::Modified(base, bits & 5),
    }
}

/// The two bytes of a special key, and the key that has them.
fn name(key: &Key) -> Option<&'static [u8; 2]> {
    let known = SPECIAL.iter().find(|(special, _)| special == key);
    known.map(|(_, name)| *name).or_else(|| mouse::name(key))
}
fn named(name: [u8; 2]) -> Option<Key> {
    let known = SPECIAL.iter().find(|(_, known)| **known == name);
    known.map(|(key, _)| key.clone()).or_else(|| mouse::named(name))
}

pub(crate) fn encode(key: &Key, bytes: &mut Vec<u8>) {
    match key {
        Key::Byte(b) => bytes.push(*b),
        Key::Escape => bytes.push(ESCAPE),
        Key::Enter => bytes.push(b'\r'),
        Key::Modified(key, 1) if **key == Key::Byte(b'\t') => bytes.extend(SHIFT_TAB),
        Key::Modified(key, bits) => {
            if let Some(name) = name(key) {
                bytes.extend(bu_lines::modified_key(*bits, name));
            }
        }
        Key::Paste(data) => {
            // Text with the end mark in it is two pastes, so that none of it is keys.
            let mut rest = &data[..];
            while let Some(at) = rest.windows(PASTED.len()).position(|w| w == PASTED) {
                let (piece, after) = rest.split_at(at + 1);
                bytes.extend([PASTE, piece, PASTED].concat());
                rest = after;
            }
            bytes.extend([PASTE, rest, PASTED].concat());
        }
        _ => {
            if let Some(name) = name(key) {
                bytes.push(0x80);
                bytes.extend(*name);
            }
        }
    }
}

/// The keys that the bytes of a register or of a mapping are.
pub(crate) fn decode_all(mut bytes: &[u8]) -> Vec<Key> {
    let mut keys = Vec::new();
    while let Some(unit) = bytes.units().next() {
        if let Some(rest) = bytes.strip_prefix(bu_lines::IGNORED_KEY) {
            bytes = rest;
            continue;
        }
        // The bytes of a character are its own, also where they look like a key.
        match unit.width() {
            1 => keys.extend(decode(&mut bytes)),
            width => {
                let (character, rest) = bytes.split_at(width);
                bytes = rest;
                keys.extend(character.iter().map(|&b| Key::Byte(b)));
            }
        }
    }
    keys
}

fn decode(bytes: &mut &[u8]) -> Option<Key> {
    if let Some(rest) = bytes.strip_prefix(PASTE) {
        if let Some(end) = rest.windows(PASTED.len()).position(|w| w == PASTED) {
            *bytes = &rest[end + PASTED.len()..];
            return Some(Key::Paste(rest[..end].to_vec()));
        }
    }
    if let Some(rest) = bytes.strip_prefix(SHIFT_TAB) {
        *bytes = rest;
        return Some(Key::Modified(Box::new(Key::Byte(b'\t')), 1));
    }
    if let [0x80, 0xfc, bits, 0x80, a, b, rest @ ..] = bytes {
        if let Some(key) = named([*a, *b]) {
            *bytes = rest;
            return Some(Key::Modified(
                Box::new(key),
                bu_lines::modifiers(*bits),
            ));
        }
    }
    if let [0x80, a, b, rest @ ..] = bytes {
        if let Some(key) = named([*a, *b]) {
            *bytes = rest;
            return Some(key);
        }
    }
    let (&b, rest) = bytes.split_first()?;
    *bytes = rest;
    Some(match b {
        ESCAPE => Key::Escape,
        13 => Key::Enter,
        8 | 127 => Key::Backspace,
        _ => Key::Byte(b),
    })
}
