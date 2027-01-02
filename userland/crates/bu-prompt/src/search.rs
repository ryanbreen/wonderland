//! Movement through the history, and the searches in it.
use crate::{
    editor::{takes_all, Alert, Ask, Change, Done, Editor, Fine, Host, Pending, Region, Step},
    functions::Function,
    history::History,
    keymap::{Binding, Mode},
    keys::{DELETE, ESCAPE, PASTE},
    settings::Switch,
};

/// A search that goes on while the user types.
#[derive(Clone, Debug)]
pub struct Incremental {
    pub back: bool,
    pub text: Vec<u8>,
    failed: bool,
    /// Whether the last look with a text found nothing.
    lost: bool,
    /// Whether it looked at all commands from here on, so that the next look
    /// leaves out this one.
    spent: bool,
    /// The keys of a sequence that is not complete.
    pub keys: Vec<u8>,
    /// The next character goes into the text as it is.
    quoted: bool,
    paste: Option<Vec<u8>>,
    /// Where it began.
    place: usize,
    point: usize,
    line: Vec<u8>,
    changes: Vec<Change>,
}

impl Incremental {
    /// Whether the next key is a part of a sequence or of the text.
    pub(crate) fn is_inside(&self) -> bool {
        self.paste.is_none() && (self.quoted || !self.keys.is_empty())
    }

    pub(crate) fn is_pasting(&self) -> bool {
        self.paste.is_some()
    }

    pub(crate) fn begin_paste(&mut self) {
        self.quoted = false;
        self.keys.clear();
        self.paste = Some(Vec::new());
    }

    pub fn prompt(&self) -> Vec<u8> {
        let failed = if self.failed { "failed " } else { "" };
        let name = if self.back {
            "reverse-i-search"
        } else {
            "i-search"
        };
        let start = format!("({failed}{name})`").into_bytes();
        [&start[..], &self.text, b"': "].concat()
    }
}

/// A search whose text ends with Return.
#[derive(Clone, Debug)]
pub struct Plain {
    back: bool,
    mark: u8,
    typed: Vec<u8>,
    pub(crate) paste: Option<Vec<u8>>,
}

impl Plain {
    pub fn text(&self) -> Vec<u8> {
        [&[self.mark][..], &self.typed].concat()
    }
}

impl Editor {
    /// The line of a place as it is now.
    pub(crate) fn text_at<'a>(&'a self, place: usize, history: &'a History) -> &'a [u8] {
        if place == self.place {
            &self.line
        } else {
            history.text(place).unwrap_or(&self.draft)
        }
    }

    /// Store the line that shows with its changes, and load another one of
    /// the history, or the new line after the last.
    pub(crate) fn switch(&mut self, place: usize, history: &mut History) {
        if place == self.place && !self.is_loose {
            return;
        }
        let line = std::mem::take(&mut self.line);
        let mut changes = std::mem::take(&mut self.changes);
        match history.get_mut(self.place) {
            // Its command is not in the history any more.
            _ if std::mem::take(&mut self.is_loose) => changes.clear(),
            Some(entry) => {
                if entry.text != line {
                    let old = std::mem::replace(&mut entry.text, line);
                    entry.original.get_or_insert(old);
                }
                if entry.original.as_ref() == Some(&entry.text) {
                    entry.original = None;
                }
            }
            None => self.draft = line,
        }
        if !changes.is_empty() {
            self.undone.insert(self.place, changes);
        }
        self.place = place;
        self.is_old = place < history.len();
        let text = self.text_of(place, history);
        let changes = self.undone.remove(&place).unwrap_or_default();
        self.load(text, changes);
    }

    fn text_of(&self, place: usize, history: &History) -> Vec<u8> {
        history.text(place).unwrap_or(&self.draft).to_vec()
    }

    pub(crate) fn move_history(&mut self, count: i64, history: &mut History) -> Done {
        let point = self.point;
        // The end of a line is a place of its own.
        let inside = point < self.line.len();
        let end = history.len();
        // The command after one that went is one step on.
        let on = i64::from(self.is_loose && count > 0);
        let wanted = self.place as i64 + count - on;
        let place = wanted.clamp(0, end as i64) as usize;
        let moved = place != self.place || self.is_loose;
        self.switch(place, history);
        if self.mode == Mode::Command && moved {
            // Back in the new line, the cursor is at its end.
            if place < end {
                self.point = 0;
            }
        } else if self.settings.is(Switch::HistoryPreservePoint) && moved && inside {
            self.point = point.min(self.line.len());
        }
        if moved || count == 0 || count < 0 && !history.has_begun() && self.mode != Mode::Command {
            Fine
        } else {
            Alert
        }
    }

    /// End the line. One of the history gets its old text back, because the
    /// new text is a command of its own.
    pub(crate) fn accept(&mut self, history: &mut History) -> Done {
        self.region = Region::default();
        // A line that scrolls stays as it shows.
        if !self.settings.is(Switch::HorizontalScrollMode) {
            self.point = self.line.len();
        }
        let everything = self.settings.is(Switch::RevertAllAtNewline);
        for place in 0..history.len() {
            let here = place == self.place && !self.is_loose || everything;
            if let Some(entry) = history.get_mut(place).filter(|_| here) {
                if let Some(old) = entry.original.take() {
                    entry.text = old;
                }
            }
        }
        Ask(Step::Accept)
    }

    // The search without increments.

    pub(crate) fn begin_plain(&mut self, back: bool, mark: u8) -> Done {
        self.pending = Pending::Plain(Box::new(Plain {
            back,
            mark,
            typed: Vec::new(),
            paste: None,
        }));
        Fine
    }

    pub(crate) fn plain_key(
        &mut self,
        mut search: Box<Plain>,
        byte: u8,
        history: &mut History,
    ) -> Done {
        if let Some(mut text) = search.paste.take() {
            if takes_all(&mut text, byte) {
                search.typed.extend(text);
            } else {
                search.paste = Some(text);
            }
            self.pending = Pending::Plain(search);
            return Fine;
        }
        match byte {
            b'\r' | b'\n' => {
                if !search.typed.is_empty() {
                    self.plain = std::mem::take(&mut search.typed);
                    // A new text is looked for from this command on.
                    self.last = None;
                } else if self.plain.is_empty() {
                    self.finish(Function::ViSearch);
                    return Alert;
                }
                let done = self.search_again(search.back, history);
                if matches!(done, Alert) {
                    self.point = 0;
                }
                self.finish(Function::ViSearch);
                return done;
            }
            7 | 3 => {
                self.finish(Function::Abort);
                return Alert;
            }
            8 | DELETE => {
                if search.typed.pop().is_none() {
                    self.finish(Function::Abort);
                    return Fine;
                }
                while !self.bytewise && std::str::from_utf8(&search.typed).is_err() {
                    if search.typed.pop().is_none() {
                        break;
                    }
                }
            }
            0x15 => search.typed.clear(),
            0x17 => {
                let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\n');
                while search.typed.pop_if(|b| blank(b)).is_some() {}
                while search.typed.pop_if(|b| !blank(b)).is_some() {}
            }
            _ => search.typed.push(byte),
        }
        self.pending = Pending::Plain(search);
        Fine
    }

    /// Look for the text of the last search. In a row, each one starts where
    /// the one before it ended.
    pub(crate) fn search_again(&mut self, back: bool, history: &mut History) -> Done {
        use Function::{
            NonIncrementalForwardSearchHistory, NonIncrementalForwardSearchHistoryAgain,
            NonIncrementalReverseSearchHistory, NonIncrementalReverseSearchHistoryAgain, ViSearch,
            ViSearchAgain,
        };
        let again = matches!(
            self.last,
            Some(
                NonIncrementalForwardSearchHistory
                    | NonIncrementalForwardSearchHistoryAgain
                    | NonIncrementalReverseSearchHistory
                    | NonIncrementalReverseSearchHistoryAgain
                    | ViSearch
                    | ViSearchAgain
            )
        );
        if self.plain.is_empty() {
            return Alert;
        }
        let start = if again { self.plain_place } else { self.place };
        let start = start.min(history.len());
        self.plain_place = start;
        let (wanted, begins) = match self.plain.strip_prefix(b"^") {
            Some(rest) => (rest.to_vec(), true),
            None => (self.plain.clone(), false),
        };
        let has = |place: usize| {
            let text = history.text(place).unwrap_or_default();
            if begins {
                text.starts_with(&wanted)
            } else {
                contains(text, &wanted).is_some()
            }
        };
        let found = if back {
            (0..start).rev().find(|&place| has(place))
        } else {
            (start + 1..history.len()).find(|&place| has(place))
        };
        let Some(place) = found else {
            return Alert;
        };
        self.plain_place = place;
        if self.is_vi() {
            self.switch(place, history);
            self.point = 0;
            return Fine;
        }
        // The line changes, and not the place in the history.
        let text = history.text(place).unwrap_or_default().to_vec();
        let end = self.line.len();
        self.replace(0..end, &text);
        self.point = 0;
        self.mark = self.line.len();
        let parts = || self.line.windows(wanted.len());
        let at = if back {
            parts().rposition(|part| part == wanted)
        } else {
            parts().position(|part| part == wanted)
        };
        let at = at.filter(|&at| at > 0);
        if let Some(at) = at {
            self.point = at;
            self.mark = self.point + wanted.len();
            self.region = Region(self.point..self.mark);
        }
        Fine
    }

    /// Look for a command that has the text before the cursor.
    pub(crate) fn search_prefix(
        &mut self,
        count: i64,
        anywhere: bool,
        history: &mut History,
    ) -> Done {
        use Function::{
            HistorySearchBackward, HistorySearchForward, HistorySubstringSearchBackward,
            HistorySubstringSearchForward,
        };
        let again = matches!(
            self.last,
            Some(
                HistorySearchBackward
                    | HistorySearchForward
                    | HistorySubstringSearchBackward
                    | HistorySubstringSearchForward
            )
        );
        if !again {
            self.prefix = self.line[..self.point].to_vec();
        }
        if self.prefix.is_empty() {
            return self.move_history(count, history);
        }
        let prefix = self.prefix.clone();
        let mut place = self.place;
        for _ in 0..count.unsigned_abs() {
            let has = |other: &usize| {
                let text = self.text_at(*other, history);
                let found = if anywhere {
                    contains(text, &prefix).is_some()
                } else {
                    text.starts_with(&prefix)
                };
                found && text != self.line
            };
            let found = if count < 0 {
                (0..place).rev().find(has)
            } else {
                (place + 1..history.len()).find(has)
            };
            match found {
                Some(found) => place = found,
                None => return Alert,
            }
        }
        self.switch(place, history);
        self.point = if anywhere {
            contains(&self.line, &prefix).unwrap_or(self.line.len())
        } else {
            prefix.len()
        };
        Fine
    }

    // The incremental search.

    pub(crate) fn begin_incremental(&mut self, back: bool) -> Done {
        self.pending = Pending::Incremental(Box::new(Incremental {
            back,
            text: Vec::new(),
            failed: false,
            lost: false,
            spent: false,
            keys: Vec::new(),
            quoted: false,
            paste: None,
            place: self.place,
            point: self.point,
            line: self.line.clone(),
            changes: self.changes.clone(),
        }));
        Fine
    }

    /// Show the match from this place on. `next` leaves the current one out.
    fn look(&mut self, search: &mut Incremental, next: bool, history: &mut History) -> Done {
        let wanted = search.text.clone();
        if wanted.is_empty() {
            self.region = Region::default();
            search.failed = true;
            self.ring();
            return Alert;
        }
        let shown = self.line.clone();
        let mut place = self.place;
        let mut from = Some(self.point);
        let on = |place: usize| {
            if search.back {
                place.checked_sub(1)
            } else {
                Some(place + 1).filter(|&place| place <= history.len())
            }
        };
        if search.spent {
            let Some(other) = on(place) else {
                (search.failed, search.lost) = (true, true);
                self.region = Region::default();
                return Alert;
            };
            (place, from) = (other, None);
        }
        let found = loop {
            let text = self.text_at(place, history);
            // Another command with the same text is not another match.
            let same = place != self.place && text == shown;
            let at = match from {
                Some(point) if search.back => {
                    let end = if next {
                        point.checked_sub(1)
                    } else {
                        Some(point)
                    };
                    end.and_then(|end| {
                        let end = (end + wanted.len()).min(text.len());
                        let mut parts = text[..end].windows(wanted.len());
                        parts.rposition(|part| part == wanted)
                    })
                }
                Some(point) => {
                    let start = (point + usize::from(next)).min(text.len());
                    contains(&text[start..], &wanted).map(|at| start + at)
                }
                None if same => None,
                None if search.back => {
                    let mut parts = text.windows(wanted.len());
                    parts.rposition(|part| part == wanted)
                }
                None => contains(text, &wanted),
            };
            if let Some(at) = at {
                break Some((place, at));
            }
            from = None;
            match on(place) {
                Some(other) => place = other,
                None => break None,
            }
        };
        let Some((place, at)) = found else {
            (search.failed, search.lost) = (true, true);
            // A match at the start of the line is found again.
            search.spent = !search.back || self.point > 0;
            self.region = Region::default();
            return Alert;
        };
        (search.failed, search.spent, search.lost) = (false, false, false);
        self.switch(place, history);
        self.point = at;
        self.region = Region(at..at + wanted.len());
        Fine
    }

    pub(crate) fn incremental(
        &mut self,
        mut search: Box<Incremental>,
        byte: u8,
        history: &mut History,
        host: &mut dyn Host,
    ) -> Done {
        if let Some(mut text) = search.paste.take() {
            if takes_all(&mut text, byte) {
                search.text.extend(text);
                return self.go_on(search, false, history);
            }
            search.paste = Some(text);
            self.pending = Pending::Incremental(search);
            return Fine;
        }
        if std::mem::take(&mut search.quoted) {
            search.text.push(byte);
            return self.go_on(search, false, history);
        }
        search.keys.push(byte);
        if search.keys == PASTE {
            search.begin_paste();
            self.pending = Pending::Incremental(search);
            return Fine;
        }
        // In vi's command mode, a letter is still one to look for.
        let map = self.map(match self.mode {
            Mode::Command => Mode::Insert,
            mode => mode,
        });
        if self.mode == Mode::Command && matches!(search.keys[..], [8 | DELETE]) {
            // There, this key only moves the cursor.
            return self.end_incremental(*search, history, host);
        }
        let is_ended = match &self.settings.terminators {
            Some(keys) => keys.contains(&byte),
            None => matches!(byte, ESCAPE | b'\n'),
        };
        // Escape can be the start of a paste or of another key.
        if map.goes_on(&search.keys) && (byte == ESCAPE || search.keys.len() > 1 || !is_ended) {
            self.pending = Pending::Incremental(search);
            return Fine;
        }
        if search.keys.len() == 1 && is_ended {
            search.keys.clear();
            return self.end_incremental(*search, history, host);
        }
        let function = match map.get(&search.keys) {
            Some(Binding::Run(function)) => Some(*function),
            _ => None,
        };
        // This key ends a search also where it has no command.
        let function = match search.keys[..] {
            [7] if function == Some(Function::SelfInsert) => Some(Function::Abort),
            _ => function,
        };
        use Function::{
            Abort, BackwardDeleteChar, ForwardSearchHistory, QuotedInsert, ReverseSearchHistory,
            SelfInsert, UnixWordRubout, ViUnixWordRubout, Yank,
        };
        match function {
            Some(ReverseSearchHistory | ForwardSearchHistory) => {
                search.keys.clear();
                let back = function == Some(ReverseSearchHistory);
                // The first step the other way finds the same line again.
                let turned = std::mem::replace(&mut search.back, back) != back;
                if search.text.is_empty() {
                    search.text = self.searched.clone();
                    if search.text.is_empty() && !turned {
                        self.pending = Pending::Incremental(search);
                        return Fine;
                    }
                    return self.go_on(search, false, history);
                }
                self.go_on(search, !turned, history)
            }
            Some(BackwardDeleteChar) => {
                search.keys.clear();
                if search.text.pop().is_none() {
                    self.ring();
                }
                while !self.bytewise && std::str::from_utf8(&search.text).is_err() {
                    if search.text.pop().is_none() {
                        break;
                    }
                }
                self.go_on(search, false, history)
            }
            Some(Abort) => {
                self.switch(search.place, history);
                self.line = std::mem::take(&mut search.line);
                self.changes = std::mem::take(&mut search.changes);
                self.point = search.point;
                self.region = Region::default();
                self.finish(Abort);
                Fine
            }
            Some(UnixWordRubout | ViUnixWordRubout) => {
                search.keys.clear();
                // The rest of the word after the match joins the text.
                let start = self.point + search.text.len();
                let saved = std::mem::replace(&mut self.point, start.min(self.line.len()));
                let from = self.point;
                if self
                    .char_at(from)
                    .is_some_and(|c| crate::text::Words::Plain.has(c))
                {
                    self.move_words(1, crate::text::Words::Plain);
                }
                let more = self.line[from..self.point].to_vec();
                self.point = saved;
                if more.is_empty() {
                    search.failed |= search.text.is_empty();
                    self.pending = Pending::Incremental(search);
                    return Alert;
                }
                search.text.extend(more);
                self.go_on(search, false, history)
            }
            Some(Yank) => {
                search.keys.clear();
                let start = (self.point + search.text.len()).min(self.line.len());
                let more = self.line[start..].to_vec();
                if more.is_empty() {
                    self.pending = Pending::Incremental(search);
                    return Alert;
                }
                search.text.extend(more);
                self.go_on(search, false, history)
            }
            Some(QuotedInsert) if byte == 0x16 => {
                search.keys.clear();
                search.quoted = true;
                self.pending = Pending::Incremental(search);
                Fine
            }
            // Vi's insert mode has control characters that insert themselves, and they do so here.
            Some(SelfInsert) if byte >= b' ' => {
                search.text.append(&mut search.keys);
                let partial = std::str::from_utf8(&search.text);
                if !self.bytewise && partial.is_err_and(|error| error.error_len().is_none()) {
                    self.pending = Pending::Incremental(search);
                    return Fine;
                }
                self.go_on(search, false, history)
            }
            // Every other key ends the search, and does its own work.
            _ => self.end_incremental(*search, history, host),
        }
    }

    fn go_on(&mut self, mut search: Box<Incremental>, next: bool, history: &mut History) -> Done {
        let done = self.look(&mut search, next, history);
        self.pending = Pending::Incremental(search);
        done
    }

    /// The match becomes the line, and the keys so far are not part of the
    /// search.
    pub(crate) fn end_incremental(
        &mut self,
        search: Incremental,
        history: &mut History,
        host: &mut dyn Host,
    ) -> Done {
        let _ = (host, &history);
        if !search.text.is_empty() {
            self.searched = search.text;
        }
        if search.lost {
            // The cursor stands where the search ran out.
            self.point = if search.back { 0 } else { self.line.len() };
        }
        if search.place == self.place {
            self.mark = search.point.min(self.line.len());
        }
        self.region = Region::default();
        self.finish(Function::ReverseSearchHistory);
        // Escape ends the search, and nothing more.
        if search.keys != [ESCAPE] {
            self.push_back(&search.keys);
        }
        Fine
    }
}

/// Where a text first is in another.
fn contains(text: &[u8], wanted: &[u8]) -> Option<usize> {
    if wanted.is_empty() {
        return Some(0);
    }
    text.windows(wanted.len()).position(|part| part == wanted)
}
