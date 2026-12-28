//! Completion of words, lines, and file names in insert mode: Vim's reference manual,
//! insert.txt.
use crate::display::{Drawn, PLAIN};
use crate::edit::{Result, Visual};
use crate::motion::{next, prev, Pos};
use crate::paint::dressed;
use bu_bytes::ByteSlice;
use bu_lines::colors::Part;
use bu_lines::{classes::class, in_name, Reader};
use bu_screen::Key;
use std::{
    collections::{HashSet, VecDeque},
    str::from_utf8,
};

/// What a completion looks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum What {
    /// Words of the texts that the option complete names, or of this one.
    Words,
    Local,
    Lines,
    Files,
    /// What can come next on a command line of ex.
    Commands,
}

/// The keys that the one after Ctrl-X is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Prefix {
    Any,
    /// Ctrl-E and Ctrl-Y scroll until another key comes.
    Scroll,
}

struct Match {
    text: Vec<u8>,
    /// The name of the file it comes from, if it is not the one that is edited.
    file: Option<Vec<u8>>,
    /// It ends with a word from the next line.
    below: bool,
    /// Where it ends in this text.
    end: Option<Pos>,
}

/// A completion that has not ended.
pub(crate) struct Completion {
    what: What,
    /// It goes on after an earlier one.
    adding: bool,
    /// Where the text starts that is completed.
    start: Pos,
    /// That text as it was typed, which the matches start with.
    typed: Vec<u8>,
    /// What it was when they were looked for.
    asked: Vec<u8>,
    /// What it was before any completion, and how many keys had been typed for the change.
    before: Vec<u8>,
    keys: usize,
    matches: Vec<Match>,
    /// The last match came first.
    backward: bool,
    selected: Option<usize>,
    /// The match that is in the text, or none for what was typed.
    shown: Option<usize>,
    /// The first match of the list that the screen shows.
    first: usize,
    /// How many rows the list has on the screen.
    height: usize,
    /// Whether matches are listed on the screen.
    list: bool,
    status: String,
}

/// Moves through the matches.
#[derive(Clone, Copy, PartialEq)]
enum Move {
    Next,
    Previous,
    PageDown,
    PageUp,
}

impl Completion {
    /// The matches that start with what is typed.
    fn visible(&self, same: impl Fn(&[u8], &[u8]) -> bool) -> Vec<usize> {
        let starts = |text: &[u8]| {
            let head = text.get(..self.typed.len());
            head.is_some_and(|head| same(head, &self.typed))
        };
        (0..self.matches.len())
            .filter(|&at| starts(&self.matches[at].text))
            .collect()
    }

    fn describe(&mut self) {
        self.status = match self.selected {
            _ if self.matches.is_empty() && self.adding && self.what != What::Lines => {
                "Hit end of paragraph".into()
            }
            _ if self.matches.is_empty() => "Pattern not found".into(),
            None => "Back at original".into(),
            Some(at) if self.matches[at].below => "Word from other line".into(),
            Some(_) if self.matches.len() == 1 => "The only match".into(),
            Some(at) => {
                let count = self.matches.len();
                let number = if self.backward { count - at } else { at + 1 };
                format!("match {number} of {count}")
            }
        };
    }

    /// Whether the text is that of the match that is selected, so that a key goes after it.
    fn is_settled(&self) -> bool {
        self.selected.is_some() && self.selected == self.shown || self.matches.is_empty()
    }
}

impl Visual {
    /// What the last line says while a completion goes on.
    pub(crate) fn completing(&self) -> Option<String> {
        let mode = self.editor.flag("showmode");
        match (self.insertion.prefix, &self.insertion.completion) {
            (Some(_), _) if !mode => None,
            (Some(Prefix::Any), _) => Some("-- ^X mode (^E^F^L^N^P^V^Y)".into()),
            (Some(Prefix::Scroll), _) => Some("-- (insert) Scroll (^E/^Y)".into()),
            (None, Some(c)) if !mode => Some(c.status.clone()),
            (None, Some(c)) => {
                let name = match c.what {
                    What::Words => "Keyword completion (^N^P)",
                    What::Local => "Keyword Local completion (^N^P)",
                    What::Lines => "Whole line completion (^L^N^P)",
                    What::Files => "File name completion (^F^N^P)",
                    What::Commands => "Command-line completion (^V^N^P)",
                };
                let adding = if c.adding { "Adding " } else { "" };
                let whole = format!("-- {adding}{name} {}", c.status);
                // Measured: on a narrow screen only the last part is there.
                let ended = c.adding && c.matches.is_empty();
                Some(match whole.len() < self.screen.1.max(1) && !ended {
                    true => whole,
                    false => format!("-- {}", c.status),
                })
            }
            (None, None) => None,
        }
    }

    /// Take a key of a completion, or of one that starts. Returns whether it was one.
    pub(crate) fn completion_key(&mut self, key: &Key, character: &[u8]) -> Result<bool> {
        if let Some(prefix) = self.insertion.prefix.take() {
            if self.prefixed_key(prefix, key)? {
                return Ok(true);
            }
        }
        if self.insertion.completion.is_none() && matches!(key, Key::Byte(14 | 16 | 24)) {
            self.abbreviate()?;
        }
        let Some(c) = &self.insertion.completion else {
            let what = match key {
                Key::Byte(14 | 16) => What::Words,
                Key::Byte(24) => {
                    self.keys.pop();
                    self.insertion.prefix = Some(Prefix::Any);
                    return Ok(true);
                }
                _ => return Ok(false),
            };
            self.keys.pop();
            self.complete(what, *key == Key::Byte(16))?;
            return Ok(true);
        };
        let listed = c.list && !self.visible().is_empty();
        let settled = c.is_settled();
        let by = match (key, c.what) {
            (Key::Byte(14), _)
            | (Key::Byte(6), What::Files)
            | (Key::Byte(22 | 17), What::Commands) => Some((Move::Next, true)),
            (Key::Byte(16), _) | (Key::Byte(12), What::Lines) => Some((Move::Previous, true)),
            (Key::Down, _) if listed => Some((Move::Next, false)),
            (Key::Up, _) if listed => Some((Move::Previous, false)),
            (Key::PageDown, _) if listed => Some((Move::PageDown, false)),
            (Key::PageUp, _) if listed => Some((Move::PageUp, false)),
            _ => None,
        };
        if let Some((by, put)) = by {
            self.keys.pop();
            self.go_to(by, put)?;
            return Ok(true);
        }
        let (selected, typed) = (c.selected, c.typed.clone());
        let menu = c.list || self.has_choice(b"menu") || self.has_choice(b"menuone");
        let (start, what) = (c.start, c.what);
        match key {
            Key::Byte(24) => {
                // The next completion can go on from this one.
                self.keys.pop();
                self.insertion.prefix = Some(Prefix::Any);
                return Ok(true);
            }
            Key::Byte(25) => {
                self.keys.pop();
                self.accept(selected)?;
                return Ok(true);
            }
            Key::Byte(5) => {
                self.keys.pop();
                self.complete_with(&typed)?;
                self.end_completion();
                return Ok(true);
            }
            Key::Enter if listed && !settled && selected.is_some() => {
                self.keys.pop();
                self.accept(selected)?;
                return Ok(true);
            }
            // One more character of the match that is selected.
            Key::Byte(12) if menu && !settled => {
                self.keys.pop();
                let text = self.text_since(start);
                let longer = selected.and_then(|at| {
                    let whole = &self.insertion.completion.as_ref()?.matches[at].text;
                    let more = whole
                        .strip_prefix(&text[..])
                        .filter(|more| !more.is_empty())?;
                    Some(whole[..text.len() + next(more, 0)].to_vec())
                });
                if let Some(longer) = longer {
                    self.retype(longer)?;
                }
                return Ok(true);
            }
            Key::Backspace if menu && !(self.is_unmatched()) => {
                let mut text = self.text_since(start);
                text.truncate(prev(&text, text.len()));
                if !text.is_empty() {
                    self.keys.pop();
                    self.shorten(text)?;
                    return Ok(true);
                }
            }
            Key::Byte(_) if menu && !settled && continues(what, character) => {
                self.keys.pop();
                let text = [&self.text_since(start)[..], character].concat();
                self.retype(text)?;
                return Ok(true);
            }
            _ => (),
        }
        self.end_completion();
        Ok(false)
    }

    fn is_unmatched(&self) -> bool {
        let completion = self.insertion.completion.as_ref();
        completion.is_some_and(|c| c.matches.is_empty())
    }

    fn end_completion(&mut self) {
        self.insertion.completion = None;
        // What it put there is not the name of an abbreviation.
        self.insertion.completed = Some(self.pos);
    }

    /// Take a key after Ctrl-X. Returns whether it was one of those.
    fn prefixed_key(&mut self, prefix: Prefix, key: &Key) -> Result<bool> {
        let Key::Byte(b) = *key else {
            return Ok(false);
        };
        if prefix == Prefix::Scroll && !matches!(b, 5 | 25) {
            return Ok(false);
        }
        let what = match b {
            24 => {
                self.keys.pop();
                self.insertion.prefix = Some(prefix);
                return Ok(true);
            }
            5 | 25 => {
                self.keys.pop();
                self.insertion.completion = None;
                self.insertion.prefix = Some(Prefix::Scroll);
                let before = (self.top, self.skip, self.goal);
                // The text goes only as far as the cursor can stay on its line.
                if self
                    .scroll_screen(b, 1)
                    .is_ok_and(|there| there.row != self.pos.row)
                {
                    (self.top, self.skip, self.goal) = before;
                    self.scrolled = None;
                }
                return Ok(true);
            }
            6 => What::Files,
            12 => What::Lines,
            14 | 16 => What::Local,
            4 => return self.lacks("Completion of definitions is not available"),
            9 => return self.lacks("Completion from included files is not available"),
            11 | 20 => return self.lacks("Completion from a dictionary is not available"),
            15 | 21 => return self.lacks("Completion by a function is not available"),
            19 | b's' => return self.lacks("Spell checking is not available"),
            17 | 22 => What::Commands,
            18 => return self.lacks("Completion from registers is not available"),
            // It ends a completion.
            26 => {
                self.keys.pop();
                return Ok(true);
            }
            29 => return self.lacks("Completion from tags is not available"),
            _ => return Ok(false),
        };
        self.keys.pop();
        self.complete(what, matches!(b, 12 | 16))?;
        Ok(true)
    }

    fn lacks(&mut self, why: &str) -> Result<bool> {
        self.keys.pop();
        self.insertion.completion = None;
        self.refuse(why)?;
        Ok(true)
    }

    fn has_choice(&self, name: &[u8]) -> bool {
        let mut parts = self.editor.value("completeopt").split(|&b| b == b',');
        parts.any(|part| part == name)
    }

    /// How a match is compared with what is typed.
    fn same_case(&self, typed: &[u8]) -> impl Fn(&[u8], &[u8]) -> bool + use<> {
        let upper = from_utf8(typed).is_ok_and(|text| text.chars().any(char::is_uppercase));
        let any = self.editor.flag("ignorecase") && !(self.editor.flag("smartcase") && upper);
        move |a: &[u8], b: &[u8]| {
            a == b
                || any
                    && match (from_utf8(a), from_utf8(b)) {
                        (Ok(a), Ok(b)) => a.to_lowercase() == b.to_lowercase(),
                        _ => a.eq_ignore_ascii_case(b),
                    }
        }
    }

    fn visible(&self) -> Vec<usize> {
        let Some(c) = &self.insertion.completion else {
            return Vec::new();
        };
        match c.what {
            What::Words | What::Local => c.visible(self.same_case(&c.typed)),
            _ => c.visible(|a, b| a == b),
        }
    }

    /// The text from a place in the cursor's line up to the cursor.
    fn text_since(&self, start: Pos) -> Vec<u8> {
        let line = self.line(self.pos.row);
        line.get(start.col..self.pos.col)
            .unwrap_or_default()
            .to_vec()
    }

    /// Start a completion of what is before the cursor.
    fn complete(&mut self, what: What, backward: bool) -> Result<()> {
        self.message.clear();
        let earlier = self.insertion.completion.take().filter(|c| {
            let words = |what| matches!(what, What::Words | What::Local);
            let alike = c.what == what || words(c.what) && words(what);
            alike && c.shown.is_some() && !matches!(what, What::Files | What::Commands)
        });
        let line = self.line(self.pos.row);
        let before = &line[..self.pos.col];
        let mut start = match what {
            What::Words | What::Local => word_start(before),
            What::Lines => before
                .iter()
                .take_while(|&&b| b == b' ' || b == b'\t')
                .count(),
            What::Files => before.len() - before.iter().rev().take_while(|b| in_name(b)).count(),
            What::Commands => self
                .editor
                .endings(before)
                .map_or(before.len(), |found| found.0),
        };
        let mut keys = self.keys.len();
        let mut unedited = before[start..].to_vec();
        let mut found = None;
        let mut name = what;
        if let Some(earlier) = &earlier {
            let end = earlier.shown.and_then(|at| earlier.matches[at].end);
            if what == What::Lines {
                let below = self.lines_after(&line[start..], backward);
                if !below.is_empty() {
                    self.new_line()?;
                    self.keys.push(Key::Enter);
                    keys = self.keys.len();
                    start = self.pos.col;
                    unedited.clear();
                }
                found = Some(below);
            } else {
                name = earlier.what;
                (start, keys) = (earlier.start.col, earlier.keys);
                unedited.clone_from(&earlier.before);
                let base = self.line(self.pos.row)[start..self.pos.col].to_vec();
                found = Some(self.words_after(&base, end, start));
            }
        }
        let typed = self.text_since(Pos::new(self.pos.row, start));
        let adding = earlier.is_some();
        self.insertion.completion = Some(Completion {
            what: name,
            adding,
            start: Pos::new(self.pos.row, start),
            asked: typed.clone(),
            before: unedited,
            keys,
            typed,
            matches: Vec::new(),
            backward,
            selected: None,
            shown: None,
            first: 0,
            height: 0,
            list: false,
            status: String::new(),
        });
        match found {
            Some(found) => self.offer(found),
            None => self.look_up(backward),
        }
        let visible = self.visible();
        let Some(c) = &mut self.insertion.completion else {
            return Ok(());
        };
        if visible.is_empty() {
            c.describe();
            self.alert = self.editor.flag("errorbells");
            return Ok(());
        }
        if self.has_choice(b"longest") {
            let common = common(
                self.insertion
                    .completion
                    .as_ref()
                    .map_or(&[], |c| &c.matches),
            );
            if let Some(c) = &mut self.insertion.completion {
                if common.len() > c.typed.len() {
                    c.typed.clone_from(&common);
                    c.asked.clone_from(&common);
                    self.complete_with(&common)?;
                }
            }
        } else if !self.has_choice(b"noselect") {
            let put = !self.has_choice(b"noinsert");
            return self.go_to(if backward { Move::Previous } else { Move::Next }, put);
        }
        if let Some(c) = &mut self.insertion.completion {
            c.describe();
        }
        Ok(())
    }

    /// Look for the matches of what is typed now.
    fn look_up(&mut self, backward: bool) {
        let Some(c) = &self.insertion.completion else {
            return;
        };
        let (what, start, typed) = (c.what, c.start, c.typed.clone());
        let found = match what {
            What::Words | What::Local => self.known_words(&typed, start, what, backward),
            What::Lines => self.lines_like(&typed, backward),
            What::Files => files(&self.editor, &typed),
            What::Commands => {
                let before = &self.line(start.row)[..self.pos.col];
                let endings = self.editor.endings(before).map(|found| found.1);
                let whole = |ending: bu_lines::Ending| Match {
                    text: ending.text,
                    file: None,
                    below: false,
                    end: None,
                };
                endings.unwrap_or_default().into_iter().map(whole).collect()
            }
        };
        if let Some(c) = &mut self.insertion.completion {
            c.backward = backward;
            c.asked = typed;
        }
        self.offer(found);
    }

    fn offer(&mut self, matches: Vec<Match>) {
        let menu = self.has_choice(b"menuone") || self.has_choice(b"menu") && matches.len() > 1;
        if let Some(c) = &mut self.insertion.completion {
            (c.selected, c.shown, c.first) = (None, None, 0);
            c.matches = matches;
            c.list = menu;
            c.describe();
        }
    }

    /// The numbers of the files that the other windows show, and whether complete names the
    /// text that is edited.
    fn readers(&self, what: What) -> (bool, Vec<(Vec<u8>, Reader<'_>, bool)>) {
        if what == What::Local {
            return (true, Vec::new());
        }
        let own = self
            .editor
            .value("complete")
            .split(|&b| b == b',')
            .any(|part| part == b".");
        let included = what == What::Words;
        (own, self.editor.readers(&self.files_shown(), included))
    }

    /// The words that start with some text.
    fn known_words(&self, typed: &[u8], start: Pos, what: What, backward: bool) -> Vec<Match> {
        let same = self.same_case(typed);
        let exact = !same(b"a", b"A");
        let mut all = Found::new(backward);
        let (own, others) = self.readers(what);
        let mut words = Vec::new();
        if own {
            let last = self.editor.buffer.len();
            let around = self.without(typed, start);
            let mut look = |row: usize, side: Option<bool>| {
                words.clear();
                let line = if side.is_some() {
                    &around[..]
                } else {
                    self.line(row)
                };
                find_words(line, typed, exact, &same, &mut words);
                let wanted = |word: &&(usize, usize)| {
                    side.is_none_or(|after| after == (word.0 >= start.col))
                };
                let mut take = |&(from, to): &(usize, usize)| {
                    let moved = if side == Some(true) { typed.len() } else { 0 };
                    all.near(&line[from..to], None, Some(Pos::new(row, to + moved)));
                };
                match backward {
                    true => words.iter().rev().filter(wanted).for_each(&mut take),
                    false => words.iter().filter(wanted).for_each(&mut take),
                }
            };
            let row = start.row;
            look(row, Some(!backward));
            if backward {
                (1..row).rev().for_each(|row| look(row, None));
                (row + 1..=last).rev().for_each(|row| look(row, None));
            } else {
                (row + 1..=last).for_each(|row| look(row, None));
                (1..row).for_each(|row| look(row, None));
            }
            look(row, Some(backward));
        }
        for (name, reader, follows) in &others {
            all.turn(!follows);
            reader.each(&mut |line| {
                words.clear();
                find_words(line, typed, exact, &same, &mut words);
                for &(from, to) in &words {
                    all.far(&line[from..to], name);
                }
            });
        }
        all.list.into()
    }

    /// The cursor's line as it is without the text that is completed.
    fn without(&self, typed: &[u8], start: Pos) -> Vec<u8> {
        let line = self.line(start.row);
        let after = line.get(start.col + typed.len()..).unwrap_or_default();
        let count = typed.units().count();
        [&line[..start.col], &self.insertion.covered(count), after].concat()
    }

    /// What comes after some words elsewhere, with those words before it.
    fn words_after(&self, base: &[u8], end: Option<Pos>, own: usize) -> Vec<Match> {
        let mut all = Found::new(false);
        let last = self.editor.buffer.len();
        let row = self.pos.row;
        let line = |row| self.editor.buffer.line(row).unwrap_or_default();
        let mut take = |at: Pos| {
            let mut onward = goes_on(line(at.row), at.col, false);
            let below = onward.is_none();
            if below {
                onward = goes_on(line(at.row + 1), 0, true);
            }
            if let Some((more, to)) = onward {
                let place = Pos::new(at.row + usize::from(below), to);
                let spaced = base.last().is_some_and(|&b| b == b' ' || b == b'\t');
                let gap: &[u8] = if below && !spaced { b" " } else { b"" };
                all.near(&[base, gap, more].concat(), None, Some(place));
                if let Some(found) = all.list.back_mut().filter(|m| m.end == Some(place)) {
                    found.below = below;
                }
            }
        };
        let mut known = false;
        for at in (row..=last).chain(1..row) {
            let text = line(at);
            let mut from = 0;
            while let Some(col) = find(text, base, from) {
                let past = col + base.len();
                let whole = starts_word(text, col) && !continues_word(text, past);
                if whole && (at, col) != (row, own) {
                    known = true;
                    take(Pos::new(at, past));
                }
                from = col + 1;
            }
        }
        // Words from two lines are nowhere, but the last of them have a place.
        if let Some(end) = end.filter(|end| !known && end.col <= line(end.row).len()) {
            take(end);
        }
        all.list.into()
    }

    /// The lines that start with some text after their indent.
    fn lines_like(&self, typed: &[u8], backward: bool) -> Vec<Match> {
        let mut all = Found::new(backward);
        let (own, others) = self.readers(What::Lines);
        if own {
            let mut take = |line: &[u8]| {
                let line = line.trim_blanks();
                if !line.is_empty() && line.starts_with(typed) {
                    all.near(line, None, None);
                }
            };
            let start = Pos::new(self.pos.row, self.pos.col - typed.len());
            let around = self.without(typed, start);
            if !backward {
                take(&around);
            }
            let rows = self.other_rows(backward);
            rows.into_iter().for_each(|row| take(self.line(row)));
            if backward {
                take(&around);
            }
        }
        for (name, reader, follows) in &others {
            all.turn(!follows);
            reader.each(&mut |line| {
                let line = line.trim_blanks();
                if !line.is_empty() && line.starts_with(typed) {
                    all.far(line, name);
                }
            });
        }
        all.list.into()
    }

    /// The lines that come after a line like this one.
    fn lines_after(&self, line: &[u8], backward: bool) -> Vec<Match> {
        let mut all = Found::new(backward);
        for row in self.other_rows(backward) {
            if self.line(row).trim_blanks() == line && row < self.end() {
                let below = self.line(row + 1).trim_blanks();
                if !below.is_empty() {
                    all.near(below, None, None);
                }
            }
        }
        all.list.into()
    }

    /// The lines other than the cursor's, from there on.
    fn other_rows(&self, backward: bool) -> Vec<usize> {
        let (row, last) = (self.pos.row, self.end());
        match backward {
            true => (1..row).rev().chain((row + 1..=last).rev()).collect(),
            false => (row + 1..=last).chain(1..row).collect(),
        }
    }

    /// Go to another match, and put it in the text if wanted.
    fn go_to(&mut self, by: Move, put: bool) -> Result<()> {
        if self.is_unmatched() {
            let Some(c) = self.insertion.completion.take() else {
                return Ok(());
            };
            return self.complete(c.what, by == Move::Previous);
        }
        let visible = self.visible();
        let Some(c) = &mut self.insertion.completion else {
            return Ok(());
        };
        if visible.is_empty() {
            return Ok(());
        }
        // What was typed comes before the first match and after the last one.
        let count = visible.len();
        let here = c
            .selected
            .and_then(|at| visible.iter().position(|&v| v == at));
        let here = here.map_or(0, |at| at + 1);
        // Measured: a page is two matches less than the list has rows.
        let page = if c.height > 3 {
            c.height - 2
        } else {
            c.height.max(1)
        };
        let there = match by {
            Move::Next => (here + 1) % (count + 1),
            Move::Previous => (here + count) % (count + 1),
            Move::PageDown if here == count => 0,
            Move::PageDown => (here + page).min(count),
            Move::PageUp if here == 0 => count,
            Move::PageUp if here == 1 => 0,
            Move::PageUp => here.checked_sub(page).unwrap_or(1),
        };
        c.selected = there.checked_sub(1).map(|at| visible[at]);
        c.describe();
        let text = match c.selected {
            Some(at) => c.matches[at].text.clone(),
            None => c.typed.clone(),
        };
        if put {
            c.shown = c.selected;
            self.complete_with(&text)?;
        }
        Ok(())
    }

    /// End with a match in the text.
    fn accept(&mut self, selected: Option<usize>) -> Result<()> {
        let text = selected
            .zip(self.insertion.completion.as_ref())
            .map(|(at, c)| c.matches[at].text.clone());
        if let Some(text) = text {
            self.complete_with(&text)?;
        }
        self.end_completion();
        Ok(())
    }

    /// Take a character away from the text, which can match more then.
    fn shorten(&mut self, text: Vec<u8>) -> Result<()> {
        let count = |text: &[u8]| text.units().count();
        let Some(c) = &mut self.insertion.completion else {
            return Ok(());
        };
        if count(&text) >= count(&c.asked) {
            return self.retype(text);
        }
        if c.what == What::Local {
            c.what = What::Words;
        }
        let backward = c.backward;
        c.adding = false;
        c.typed.clone_from(&text);
        self.complete_with(&text)?;
        self.look_up(backward);
        if let Some(c) = &mut self.insertion.completion {
            c.status = "Back at original".into();
        }
        Ok(())
    }

    /// Change what is typed, and list the matches of that.
    fn retype(&mut self, text: Vec<u8>) -> Result<()> {
        if let Some(c) = &mut self.insertion.completion {
            c.typed.clone_from(&text);
            c.shown = None;
        }
        self.complete_with(&text)?;
        let visible = self.visible();
        if let Some(c) = &mut self.insertion.completion {
            if let Some(at) = c.selected.filter(|at| !visible.contains(at)) {
                let after = visible.iter().find(|&&v| v > at).or(visible.last());
                c.selected = after.copied().or(c.selected);
            }
        }
        Ok(())
    }

    /// Put other text where the one is that is completed.
    fn complete_with(&mut self, text: &[u8]) -> Result<()> {
        let Some(c) = &self.insertion.completion else {
            return Ok(());
        };
        let (start, keys, before) = (c.start, c.keys, c.before.clone());
        let old = self.text_since(start);
        let same = shared(&old, text);
        self.replace_before(&old[same..], &text[same..])?;
        // A repeat of the change types the text, and completes nothing.
        let same = shared(&before, text);
        self.keys.truncate(keys);
        let erased = before[same..].units().count();
        self.keys.extend(vec![Key::Backspace; erased]);
        if same < text.len() {
            let more = text[same..].to_vec();
            match self.insertion.replacing() {
                true => self.keys.extend(more.into_iter().map(Key::Byte)),
                false => self.keys.push(Key::Paste(more)),
            }
        }
        Ok(())
    }

    /// Draw the list of the matches over the text.
    pub(crate) fn draw_matches(&mut self, drawn: &mut Drawn) {
        let visible = self.visible();
        let here = self.pos;
        let Some(c) = &self.insertion.completion else {
            return;
        };
        if self.insertion.prefix.is_some() || !c.list || visible.is_empty() || !self.inserting {
            return;
        }
        let rows = self.rows();
        let (down, _) = self.cell(&rows, here);
        let col = drawn.corner.1 + self.cell(&rows, c.start).1;
        let skip = if here.row == self.top { self.skip } else { 0 };
        let row = drawn.cursor.0 - 1;
        let above = row - down;
        let below = above + self.tall(here.row).saturating_sub(skip);
        let (bottom, cols) = (drawn.lines.len(), self.screen.1.max(1));
        let most = match self.editor.num("pumheight") {
            0 => usize::MAX,
            most => most,
        };
        let height = visible.len().min(most);
        // Measured: it goes above the line where it does not fit below, with two more rows,
        // and the line is in the lower half of the screen.
        let up = row + height + 2 >= bottom && 2 * row > bottom && above > 0;
        let height = height.min(if up {
            above
        } else {
            bottom.saturating_sub(below)
        });
        if height == 0 {
            return;
        }
        let texts = visible.iter().map(|&at| &c.matches[at]);
        let wide = texts
            .clone()
            .map(|m| PLAIN.width(&m.text))
            .max()
            .unwrap_or(0);
        let files = texts.clone().filter_map(|m| m.file.as_ref());
        let files = files.map(|file| PLAIN.width(file) + 1).max().unwrap_or(0);
        let whole = wide + files;
        // Measured: the bar beside a list that is longer has a blank before it.
        let bar = usize::from(visible.len() > height);
        let least = self.editor.num("pumwidth");
        let room = cols.saturating_sub(col + bar);
        let (col, width) = match room {
            _ if room >= least => (col, room.min(least.max(whole + 1 + bar))),
            _ if room > whole => (col, room - 1),
            _ if room == whole => (col, room),
            _ => {
                let width = whole.min(least).min(cols - bar);
                (cols - bar - width, width)
            }
        };
        let selected = c
            .selected
            .and_then(|at| visible.iter().position(|&v| v == at));
        let looks = [
            Part::Pmenu,
            Part::PmenuSel,
            Part::PmenuSbar,
            Part::PmenuThumb,
        ];
        let [plain, picked, side, held] = looks.map(|part| self.look_of(part));
        let first = scrolled(c.first, selected, height, visible.len());
        let top = if up { above - height } else { below };
        let chosen = |at: usize| Some(at) == selected;
        let thumb = first * height / visible.len()..(first + height) * height / visible.len();
        for (at, line) in drawn.lines[top..top + height].iter_mut().enumerate() {
            let found = &c.matches[visible[first + at]];
            let mut text = crate::display::one_row(&found.text, 0, width);
            let mut cells = PLAIN.width(&text);
            if let Some(file) = found.file.as_ref().filter(|_| wide + 1 < width) {
                text.resize(text.len() + wide + 1 - cells, b' ');
                text.extend(crate::display::one_row(file, 0, width - wide - 1));
                cells = wide + 1 + PLAIN.width(file).min(width - wide - 1);
            }
            text.resize(text.len() + width - cells, b' ');
            let pad = usize::from(col > 0);
            text.splice(0..0, vec![b' '; pad]);
            let mut piece = dressed(if chosen(first + at) { picked } else { plain }, &text);
            if bar > 0 {
                piece.extend(dressed(if thumb.contains(&at) { held } else { side }, b" "));
            }
            *line = covered(line, col - pad, pad + width + bar, &piece);
        }
        if let Some(c) = &mut self.insertion.completion {
            (c.first, c.height) = (first, height);
        }
    }
}

/// The first match of a list that shows the one that is selected.
fn scrolled(first: usize, selected: Option<usize>, height: usize, count: usize) -> usize {
    let last = count - height;
    let Some(at) = selected else {
        return first.min(last);
    };
    // Measured: up to three others stay in sight on its both sides.
    let near = ((height - 1) / 2).min(3);
    let first = if at >= first + height {
        match at == first + height && near > 0 {
            true => at + 1 + near - height,
            false => at - near,
        }
    } else {
        first.max((at + 1 + near).saturating_sub(height))
    };
    first.min(at.saturating_sub(near)).min(last)
}

/// A row of the screen with something else in some of its cells.
pub(crate) fn covered(row: &[u8], col: usize, width: usize, piece: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(row.len() + piece.len());
    let (mut rest, mut used) = (row, 0);
    // How the row's text looks where the piece ends.
    let mut look: &[u8] = b"";
    let mut done = false;
    while let Some(unit) = rest.units().next() {
        if rest.starts_with(b"\x1b[") {
            let end = rest
                .iter()
                .position(|&b| b == b'm')
                .map_or(rest.len(), |at| at + 1);
            look = &rest[..end];
            if used <= col || done {
                out.extend_from_slice(look);
            }
            rest = &rest[end..];
            continue;
        }
        let cells = PLAIN.cells(unit, used);
        let past = used + cells;
        if !done && past > col {
            out.resize(out.len() + col.saturating_sub(used), b' ');
        }
        if !done && past > col + width {
            out.extend(b"\x1b[m");
            out.extend(piece);
            out.extend_from_slice(look);
            done = true;
            if used < col + width {
                out.resize(out.len() + past - col - width, b' ');
                (rest, used) = (&rest[unit.width()..], past);
                continue;
            }
        }
        if past <= col || done {
            out.extend_from_slice(&rest[..unit.width()]);
        }
        (rest, used) = (&rest[unit.width()..], past);
    }
    if !done {
        out.resize(out.len() + col.saturating_sub(used), b' ');
        out.extend(b"\x1b[m");
        out.extend(piece);
    }
    out
}

/// The matches so far, each once.
struct Found {
    list: VecDeque<Match>,
    known: HashSet<Vec<u8>>,
    backward: bool,
    /// Where the last one is, and whether the next one is the first of its file.
    last: usize,
    fresh: bool,
}

impl Found {
    fn new(backward: bool) -> Self {
        Self {
            list: VecDeque::new(),
            known: HashSet::new(),
            backward,
            last: 0,
            fresh: false,
        }
    }

    /// Add one of the text that is edited, in the order that it is read.
    fn near(&mut self, text: &[u8], file: Option<Vec<u8>>, end: Option<Pos>) {
        if self.known.contains(text) {
            return;
        }
        self.known.insert(text.to_vec());
        let found = Match {
            text: text.to_vec(),
            file,
            below: false,
            end,
        };
        if self.backward {
            self.list.push_front(found);
            self.last = 0;
        } else {
            self.list.push_back(found);
            self.last = self.list.len() - 1;
        }
    }

    /// Another file comes, or more of the same ones.
    fn turn(&mut self, fresh: bool) {
        self.fresh |= fresh;
    }

    /// Add one of another file, which is always read from its start.
    fn far(&mut self, text: &[u8], file: &[u8]) {
        if self.known.contains(text) {
            return;
        }
        self.known.insert(text.to_vec());
        // Measured: backward, the first one of a file goes before the last one that was
        // found, and the others after it.
        let before = std::mem::take(&mut self.fresh) && self.backward || self.list.is_empty();
        let at = self.last + usize::from(!before);
        let found = Match {
            text: text.to_vec(),
            file: Some(file.to_vec()),
            below: false,
            end: None,
        };
        self.list.insert(at, found);
        self.last = at;
    }
}

trait Blanks {
    /// A line without its indent.
    fn trim_blanks(&self) -> &Self;
}

impl Blanks for [u8] {
    fn trim_blanks(&self) -> &Self {
        &self[self
            .iter()
            .take_while(|&&b| b == b' ' || b == b'\t')
            .count()..]
    }
}

/// The class of the character at a place: 2 and more are those of words.
fn class_at(line: &[u8], at: usize) -> (u16, usize) {
    match line.get(at) {
        None => (0, 0),
        Some(&b) if b.is_ascii() => {
            let word = b.is_ascii_alphanumeric() || b == b'_';
            (if word { 2 } else { u16::from(b > b' ') }, 1)
        }
        Some(_) => match line[at..].units().next() {
            Some(unit) => (unit.scalar().map_or(1, class), unit.width()),
            None => (0, 0),
        },
    }
}

fn class_before(line: &[u8], at: usize) -> u16 {
    match at {
        0 => 0,
        _ => class_at(line, prev(line, at)).0,
    }
}

fn starts_word(line: &[u8], at: usize) -> bool {
    let own = class_at(line, at).0;
    own > 1 && class_before(line, at) != own
}

fn continues_word(line: &[u8], at: usize) -> bool {
    let own = class_at(line, at).0;
    own > 1 && class_before(line, at) == own
}

/// Where the word starts that ends at the end of some text.
fn word_start(text: &[u8]) -> usize {
    let mut at = text.len();
    while at > 0 && class_before(text, at) > 1 {
        at = prev(text, at);
        if class_before(text, at) != class_at(text, at).0 {
            break;
        }
    }
    at
}

/// What comes at a place up to the end of the next word, or of the line, and where that ends.
/// It is on the line below.
fn goes_on(line: &[u8], at: usize, below: bool) -> Option<(&[u8], usize)> {
    let indent = line.len() - line.trim_blanks().len();
    let at = if below { indent } else { at };
    let to = first_word(line, at).map_or(line.len(), |(_, to)| to);
    (at < to).then(|| (&line[at..to], to))
}

fn word_end(line: &[u8], at: usize) -> usize {
    let (own, mut width) = class_at(line, at);
    let mut end = at;
    loop {
        end += width;
        let (class, more) = class_at(line, end);
        if class != own || more == 0 {
            return end;
        }
        width = more;
    }
}

/// The first word at a place or after it.
fn first_word(line: &[u8], mut at: usize) -> Option<(usize, usize)> {
    loop {
        let (class, width) = class_at(line, at);
        if width == 0 {
            return None;
        }
        if class > 1 {
            return Some((at, word_end(line, at)));
        }
        at += width;
    }
}

/// Where a text that is not empty comes next in a line.
fn find(line: &[u8], text: &[u8], from: usize) -> Option<usize> {
    let first = text.first()?;
    let mut at = from;
    loop {
        at += line.get(at..)?.iter().position(|b| b == first)?;
        if line[at..].starts_with(text) {
            return Some(at);
        }
        at += 1;
    }
}

/// The words of a line that start with some text and have two characters at least.
fn find_words(
    line: &[u8],
    typed: &[u8],
    exact: bool,
    same: &impl Fn(&[u8], &[u8]) -> bool,
    out: &mut Vec<(usize, usize)>,
) {
    let mut at = 0;
    if exact && !typed.is_empty() {
        while let Some(found) = find(line, typed, at) {
            at = found;
            if !starts_word(line, at) {
                at += next(typed, 0);
                continue;
            }
            let end = word_end(line, at);
            if end >= at + typed.len() && next(line, at) < end {
                out.push((at, end));
            }
            at = end;
        }
        return;
    }
    while let Some((from, to)) = first_word(line, at) {
        let head = line.get(from..from + typed.len());
        if next(line, from) < to && to - from >= typed.len() && head.is_some_and(|h| same(h, typed))
        {
            out.push((from, to));
        }
        at = to;
    }
}

/// Whether a character can go on with what is completed.
fn continues(what: What, character: &[u8]) -> bool {
    let class = class_at(character, 0).0;
    match what {
        What::Words | What::Local => class > 1,
        What::Lines => character.first().is_some_and(|b| !b.is_ascii_control()),
        What::Files | What::Commands => character.first().is_some_and(in_name),
    }
}

/// How much two texts have in common at their start, in whole characters.
fn shared(a: &[u8], b: &[u8]) -> usize {
    let mut same = 0;
    for (x, y) in a.units().zip(b.units()) {
        if x != y {
            break;
        }
        same += x.width();
    }
    same
}

fn common(matches: &[Match]) -> Vec<u8> {
    let Some((first, rest)) = matches.split_first() else {
        return Vec::new();
    };
    let len = rest.iter().fold(first.text.len(), |len, found| {
        shared(&first.text[..len], &found.text)
    });
    first.text[..len].to_vec()
}

/// The names of the files that start with some text.
fn files(editor: &bu_lines::Editor, typed: &[u8]) -> Vec<Match> {
    let at = typed
        .iter()
        .rposition(|&b| b == b'/')
        .map_or(0, |at| at + 1);
    let (folder, start) = typed.split_at(at);
    let names = editor.files_in(folder, start);
    let whole = |name: Vec<u8>| Match {
        text: [folder, &name].concat(),
        file: None,
        below: false,
        end: None,
    };
    names.into_iter().map(whole).collect()
}
