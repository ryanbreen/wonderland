//! The line that a colon or a search is typed on. Vim's reference manual, cmdline.txt:
//! cmdline-editing, cmdline-history, and cmdline-completion.
use crate::{
    digraph::{Pair, Taken},
    display::{cut_middle, one_row, with_carets, wrapped, PLAIN},
    edit::{control, word, Visual, EXPRESSION, LEAVE, TEXT},
    insert::{plain_key, Quote},
    motion::{next, prev},
    paint::dressed,
};
use bu_bytes::ByteSlice;
use bu_lines::colors::Look;
use bu_lines::{history_of, Ending, History, RegisterShape};
use bu_screen::Key;

#[derive(Default)]
pub struct Prompt {
    line: Vec<u8>,
    cursor: usize,
    /// The lines of colons, those of searches, and those that only functions have here.
    histories: [History; 5],
    /// Which line of a history shows, and what was typed.
    recalled: Option<(usize, Vec<u8>)>,
    wait: Option<Wait>,
    /// Whether the mappings of a language are for a line that is no pattern: after Ctrl-^.
    pub(crate) language: bool,
    choice: Option<Choice>,
    /// The names that Ctrl-D wrote, with the lines above them.
    pub(crate) listing: Option<Vec<Vec<u8>>>,
    /// Whether a row of names was under those.
    pub(crate) raised: bool,
}

/// A line of a list, with dots in its middle where it has no room.
fn cut_line(line: &[u8], room: usize) -> Vec<u8> {
    let line = with_carets(line);
    match PLAIN.width(&line) > room && room > 3 {
        true => cut_middle(&line, room, (room - 3) / 2),
        false => line.into_owned(),
    }
}

/// What the next key goes to.
enum Wait {
    /// Ctrl-V: the line takes it as it is.
    Character(Quote),
    /// Ctrl-K: it is one of two characters that stand for another one.
    Pair(Pair),
    /// Ctrl-R: it names a register.
    Register,
    /// Ctrl-\: Ctrl-N and Ctrl-G leave the line.
    Leave,
}

/// The names that Tab goes through.
struct Choice {
    start: usize,
    typed: Vec<u8>,
    endings: Vec<Ending>,
    /// The one on the line, or none for what was typed.
    selected: Option<usize>,
    /// The first one that the row of names shows.
    first: usize,
    /// Whether there is a row of names.
    row: bool,
    /// How many of the parts of wildmode were for the keys so far.
    parts: usize,
}

/// What a Tab does: a part of the option wildmode. Vim's reference manual, wildmode.
#[derive(Clone, Copy, Default)]
struct Part {
    full: bool,
    longest: bool,
    list: bool,
    /// The names show, and none is on the line.
    unselected: bool,
}

/// Whether a path ends where a name of the folder or the menu before it can follow.
fn is_folder(path: &[u8], menus: bool) -> bool {
    let end = if menus { b'.' } else { b'/' };
    path.last() == Some(&end) && folder(path, menus) == path.len()
}

/// Where the last name of a path starts: after a slash, or in the menus after a dot.
fn folder(path: &[u8], menus: bool) -> usize {
    let ends = |&at: &usize| match menus {
        true => b". 	".contains(&path[at]) && (at == 0 || path[at - 1] != b'\\'),
        false => path[at] == b'/',
    };
    (0..path.len()).rev().find(ends).map_or(0, |at| at + 1)
}

/// What the Tab after some others does. The last part of wildmode is for all that follow.
fn part(wildmode: &[u8], at: usize) -> (Part, bool) {
    let mut parts = wildmode.split(|&b| b == b',');
    let last = parts.clone().count() - 1;
    let words = parts.nth(at.min(last)).unwrap_or_default();
    let has = |wanted: &[u8]| words.split(|&b| b == b':').any(|word| word == wanted);
    let part = Part {
        full: has(b"full"),
        longest: has(b"longest"),
        list: has(b"list"),
        unselected: has(b"noselect"),
    };
    (part, at > last)
}

impl Prompt {
    pub(crate) fn line(&self) -> &[u8] {
        &self.line
    }
    pub(crate) fn before_cursor(&self) -> &[u8] {
        &self.line[..self.cursor]
    }
    /// Whether the next key is data, and not a command or a mapping.
    pub(crate) fn quoting(&self) -> bool {
        self.wait.is_some()
    }
    /// Whether a key is the one after Ctrl-\ that leaves the line.
    pub(crate) fn leaves(&self, key: &Key) -> bool {
        matches!(self.wait, Some(Wait::Leave)) && matches!(key, Key::Byte(14 | 7))
    }
    /// The sign of the key that the next one belongs to.
    pub(crate) fn waiting(&self) -> &[u8] {
        match &self.wait {
            Some(Wait::Character(_)) => b"^",
            Some(Wait::Pair(pair)) => pair.sign(),
            Some(Wait::Register) => b"\"",
            Some(Wait::Leave) | None => b"",
        }
    }
    /// The mouse ends what waits for a key. Returns whether it did.
    pub(crate) fn stops_waiting(&mut self) -> bool {
        self.wait
            .take()
            .is_some_and(|wait| !matches!(wait, Wait::Leave))
    }
    /// Put the cursor at a place in the line.
    pub(crate) fn point(&mut self, at: usize) {
        self.cursor = at.min(self.line.len());
    }
    pub(crate) fn insert(&mut self, text: &[u8]) {
        self.line
            .splice(self.cursor..self.cursor, text.iter().copied());
        self.cursor += text.len();
    }
    /// The lines of a kind that were typed, the last one at the end.
    pub(crate) fn history(&self, kind: u8) -> &[Vec<u8>] {
        &self.histories[history_of(kind)].lines
    }
    /// Start with the lines of the last sessions, or give those for the next one. The newest
    /// is the first.
    pub(crate) fn exchange(&mut self, lines: &mut [Vec<Vec<u8>>; 2], starts: bool) {
        for (history, lines) in self.histories.iter_mut().zip(lines) {
            // The startup files can have added some, which are newer.
            lines.reverse();
            let own = std::mem::take(&mut history.lines);
            history.numbers = (1..=lines.len()).collect();
            history.made = lines.len();
            history.lines = std::mem::replace(lines, own.clone());
            if starts {
                lines.clear();
                own.iter().for_each(|line| history.add(line));
            }
            lines.reverse();
        }
    }
    /// Keep a line in the history of its kind.
    pub(crate) fn remember(&mut self, kind: u8, line: &[u8]) {
        self.histories[history_of(kind)].add(line);
    }
    /// Give the histories to a function, or take them back.
    pub(crate) fn lend(&mut self, to: &mut [History; 5]) {
        std::mem::swap(&mut self.histories, to);
    }
    /// Print the lines of a history from a number to another. One below 0 counts from the
    /// end. Vim's reference manual, :history.
    pub(crate) fn show_history(
        &self,
        searches: bool,
        first: isize,
        last: isize,
        cols: usize,
    ) -> Vec<u8> {
        let history = &self.histories[usize::from(searches)];
        let count = history.lines.len();
        let number = |end: isize| match end {
            0.. => end.unsigned_abs(),
            _ => {
                let at = count.checked_sub(end.unsigned_abs());
                at.map_or(0, |at| history.numbers[at])
            }
        };
        let range = number(first)..=number(last);
        let name = if searches { "search" } else { "cmd" };
        let mut out = format!("      #  {name} history\n").into_bytes();
        for (at, (line, number)) in history.lines.iter().zip(&history.numbers).enumerate() {
            if range.contains(number) {
                let sign = if at + 1 == count { '>' } else { ' ' };
                out.extend(format!("{sign}{number:>6}  ").bytes());
                out.extend(cut_line(line, cols.saturating_sub(10)));
                out.push(b'\n');
            }
        }
        out
    }
    /// Keep as many lines in each history as the option history says.
    pub(crate) fn forget(&mut self, most: usize) {
        for history in &mut self.histories {
            let over = history.lines.len().saturating_sub(most);
            history.lines.drain(..over);
            history.numbers.drain(..over);
        }
    }
    /// Edit a line, from a column on.
    pub(crate) fn start(&mut self, line: Vec<u8>, col: usize) {
        self.cursor = col.min(line.len());
        self.line = line;
        // The names and the lines of the history were for the line before.
        (self.choice, self.recalled) = (None, None);
    }
    /// Put the line aside with all that belongs to it. The histories stay.
    pub(crate) fn hold(&mut self) -> Self {
        let histories = std::mem::take(&mut self.histories);
        std::mem::replace(
            self,
            Self {
                histories,
                ..Self::default()
            },
        )
    }
    /// Go on with that line.
    pub(crate) fn resume(&mut self, line: Self) {
        let histories = std::mem::take(&mut self.histories);
        *self = Self { histories, ..line };
    }
    /// Take the line away. The history of its kind keeps it.
    pub(crate) fn finish(&mut self, kind: u8) -> Vec<u8> {
        let line = self.drop_line();
        if kind != TEXT && !line.is_empty() {
            self.remember(kind, &line);
        }
        line
    }
    /// Take the line away.
    pub(crate) fn drop_line(&mut self) -> Vec<u8> {
        let line = std::mem::take(&mut self.line);
        self.cursor = 0;
        self.recalled = None;
        self.wait = None;
        self.choice = None;
        self.listing = None;
        self.raised = false;
        line
    }
    pub(crate) fn erase(&mut self, start: usize) {
        let start = start.min(self.cursor);
        self.line.drain(start..self.cursor);
        self.cursor = start;
    }
    fn set(&mut self, line: Vec<u8>) {
        self.cursor = line.len();
        self.line = line;
    }
    /// Show an earlier or a later line of the history: with `alike` the next one that starts
    /// with what was typed.
    fn recall(&mut self, kind: u8, earlier: bool, alike: bool) {
        if kind == TEXT {
            return;
        }
        let history = &self.histories[history_of(kind)].lines;
        let count = history.len();
        let (at, typed) = match self.recalled.take() {
            // A command can have taken lines out of the history.
            Some((at, typed)) => (at.min(count), typed),
            // Nothing is later than the line that is typed.
            None if !earlier => return,
            None => (count, self.line.clone()),
        };
        let fits = |at: &usize| !alike || history[*at].starts_with(&typed);
        let found = match earlier {
            true => (0..at).rev().find(fits),
            false => (at + 1..count).find(fits).or(Some(count)),
        };
        let at = found.unwrap_or(at);
        let line = history.get(at).unwrap_or(&typed).clone();
        if found.is_some() {
            self.set(line);
        }
        self.recalled = Some((at, typed));
    }
    /// The start of the word before the cursor.
    fn word_start(&self) -> usize {
        let kind = |at: usize| match self.line[at] {
            b if b.is_ascii_whitespace() => 0,
            b if word(b) => 1,
            _ => 2,
        };
        let mut at = self.cursor;
        while at > 0 && kind(at - 1) == 0 {
            at -= 1;
        }
        let class = at.checked_sub(1).map(kind);
        while at > 0 && Some(kind(at - 1)) == class {
            at -= 1;
        }
        at
    }
    /// Move the cursor over a word that ends at a blank.
    fn skip_word(&mut self, right: bool) {
        let line = &self.line;
        loop {
            let there = match right {
                true => next(line, self.cursor).min(line.len()),
                false => prev(line, self.cursor),
            };
            if there == self.cursor {
                return;
            }
            self.cursor = there;
            let stop = match right {
                true => line.get(there) == Some(&b' '),
                false => there == 0 || line[there - 1] == b' ',
            };
            if stop {
                return;
            }
        }
    }
    /// Keys that move the cursor or erase text. Returns whether this was one.
    pub(crate) fn edit(&mut self, key: &Key) -> bool {
        let line = &self.line;
        match key {
            Key::Left => self.cursor = prev(line, self.cursor),
            Key::Right => self.cursor = next(line, self.cursor).min(line.len()),
            Key::Home | Key::Byte(2) => self.cursor = 0,
            Key::End | Key::Byte(5) => self.cursor = line.len(),
            Key::Modified(key, _) if **key == Key::Left => self.skip_word(false),
            Key::Modified(key, _) if **key == Key::Right => self.skip_word(true),
            Key::Byte(21) => self.erase(0),
            Key::Byte(23) => self.erase(self.word_start()),
            Key::Delete if self.cursor < line.len() => {
                self.line.drain(self.cursor..next(&self.line, self.cursor));
            }
            Key::Backspace | Key::Delete => self.erase(prev(line, self.cursor)),
            _ => return false,
        }
        true
    }
    fn is_unselected(&self) -> bool {
        let choice = self.choice.as_ref();
        choice.is_some_and(|choice| choice.selected.is_none())
    }
    fn select(&mut self, selected: Option<usize>) {
        let Some(choice) = &mut self.choice else {
            return;
        };
        choice.selected = selected;
        let text = selected.map_or(&choice.typed, |at| &choice.endings[at].text);
        let start = choice.start.min(self.cursor);
        self.line.splice(start..self.cursor, text.iter().copied());
        self.cursor = start + text.len();
    }
    /// Go to the next name, or to the one before. After the last comes what was typed.
    fn step(&mut self, back: bool) {
        let Some(choice) = &self.choice else {
            return;
        };
        let count = choice.endings.len();
        let selected = match (choice.selected, back) {
            (None, false) => Some(0),
            (None, true) => Some(count - 1),
            (Some(at), false) => Some(at + 1).filter(|&at| at < count),
            (Some(at), true) => at.checked_sub(1),
        };
        self.select(selected);
    }
    /// The row of names that Tab goes through.
    pub(crate) fn names(&mut self, cols: usize, [line, picked]: [Look; 2]) -> Option<Vec<u8>> {
        let choice = self.choice.as_mut().filter(|choice| choice.row)?;
        let wide = |at: usize| PLAIN.width(&choice.endings[at].name) + 2;
        // Two columns at the start are for a <, and one at the end is for a >.
        let last = |first: usize| {
            let mut used = if first > 0 { 2 } else { 0 };
            let fits = |at: &usize| {
                used += wide(*at);
                used < cols || *at == first
            };
            (first..choice.endings.len()).take_while(fits).last()
        };
        let selected = choice.selected.unwrap_or(0);
        if selected < choice.first {
            let shows = |first: &usize| last(*first) >= Some(selected);
            choice.first = (0..=selected).find(shows).unwrap_or(selected);
        } else if last(choice.first) < Some(selected) {
            choice.first = selected;
        }
        let end = last(choice.first)?;
        let mut row = Vec::new();
        let mut used = 0;
        let mut put = |row: &mut Vec<u8>, look: Look, text: &[u8]| {
            let text = one_row(text, 0, cols.saturating_sub(used));
            used += PLAIN.width(&text);
            row.extend(dressed(look, &text));
        };
        if choice.first > 0 {
            put(&mut row, line, b"< ");
        }
        for at in choice.first..=end {
            let name = &choice.endings[at].name;
            put(
                &mut row,
                if choice.selected == Some(at) {
                    picked
                } else {
                    line
                },
                name,
            );
            put(&mut row, line, b"  ");
        }
        if end + 1 < choice.endings.len() {
            put(&mut row, line, b">");
        }
        let blanks = vec![b' '; cols];
        put(&mut row, line, &blanks);
        Some(row)
    }
}

/// What the names of a word have in common at their start.
pub(crate) fn common(endings: &[Ending]) -> Vec<u8> {
    let mut all = endings.iter().map(|ending| &ending.text[..]);
    let text = all.next().unwrap_or_default();
    let mut end = text.len();
    for other in all {
        let same = text[..end].iter().zip(other).take_while(|(a, b)| a == b);
        end = same.count();
    }
    while !text.is_boundary(end) {
        end -= 1;
    }
    // Half of a backslash and its character is no part of a name.
    let marks = text[..end].iter().rev().take_while(|&&b| b == b'\\');
    text[..end - marks.count() % 2].to_vec()
}

/// A list of names in columns, each as wide as the longest one.
fn columns(endings: &[Ending], cols: usize) -> Vec<Vec<u8>> {
    let widths = endings.iter().map(|ending| PLAIN.width(&ending.name));
    let wide = widths.max().unwrap_or(0) + 2;
    let height = endings.len().div_ceil((cols / wide).max(1));
    let mut rows = vec![Vec::new(); height];
    for (at, ending) in endings.iter().enumerate() {
        let row: &mut Vec<u8> = &mut rows[at % height];
        let blanks = (at / height * wide).saturating_sub(PLAIN.width(row));
        row.resize(row.len() + blanks, b' ');
        row.extend(one_row(&ending.name, 0, cols));
    }
    rows
}

impl Visual {
    /// Take a key of a command line or a search. Returns the line when Enter ends it.
    pub(crate) fn prompt_key(&mut self, kind: u8, key: Key, character: &[u8]) -> Option<Vec<u8>> {
        if let Some(wait) = self.prompt.wait.take() {
            return match wait {
                Wait::Character(quote) => self.prompt_quote(kind, quote, key, character),
                Wait::Pair(pair) => {
                    match pair.take(&self.editor, &key, character) {
                        Taken::First(pair) => self.prompt.wait = Some(Wait::Pair(pair)),
                        Taken::Text(text) => self.prompt.insert(&text),
                        Taken::Nothing => {}
                    }
                    None
                }
                Wait::Register => {
                    self.prompt_register(kind, &key);
                    None
                }
                Wait::Leave if key == Key::Byte(b'e') && kind != EXPRESSION && kind != TEXT => {
                    // Vim's reference manual, c_CTRL-\_e: the value takes the place of the line.
                    self.rewrites = true;
                    self.prompt_register(kind, &Key::Byte(EXPRESSION));
                    None
                }
                Wait::Leave => {
                    // Any other key is text, and so is the Ctrl-\ before it.
                    let text = plain_key(&key, character).unwrap_or_default();
                    self.prompt.insert(&[&[LEAVE], text].concat());
                    None
                }
            };
        }
        self.prompt.forget(self.editor.num("history"));
        let key = match key {
            Key::Modified(base, _) if matches!(*base, Key::Home | Key::End) => *base,
            Key::Modified(base, _) if matches!(*base, Key::Up | Key::PageUp) => Key::PageUp,
            Key::Modified(base, _) if matches!(*base, Key::Down | Key::PageDown) => Key::PageDown,
            key => key,
        };
        let shift_tab = Key::Modified(Box::new(Key::Byte(b'\t')), 1);
        let completes = kind == b':' && self.completes(&key);
        if let Some(row) = self.prompt.choice.as_ref().map(|choice| choice.row) {
            if completes {
                self.next_part();
                return None;
            }
            let back = match key {
                Key::Byte(14) => Some(false),
                Key::Byte(16) => Some(true),
                Key::Right if row => Some(false),
                Key::Left if row => Some(true),
                ref key if *key == shift_tab => Some(true),
                _ => None,
            };
            if let Some(back) = back {
                self.prompt.step(back);
                return None;
            }
            match key {
                Key::Up if row => {
                    self.leave_folder();
                    return None;
                }
                Key::Down if row => {
                    let menus = self.editor.is_menu_word(self.prompt.before_cursor());
                    match is_folder(self.prompt.before_cursor(), menus) {
                        true => _ = self.complete_line(false),
                        false if menus => self.prompt.choice = None,
                        false => {}
                    }
                    return None;
                }
                // Measured: this goes into a menu too, and runs the command only for an item.
                Key::Enter | Key::Byte(10)
                    if row
                        && self.editor.is_menu_word(self.prompt.before_cursor())
                        && is_folder(self.prompt.before_cursor(), true) =>
                {
                    self.complete_line(false);
                    return None;
                }
                // Without a name on the line Ctrl-Y has nothing to take.
                Key::Byte(b @ (5 | 25)) if b == 5 || self.prompt.is_unselected() => {
                    self.prompt.select(None);
                    self.prompt.choice = None;
                    return None;
                }
                _ => self.prompt.choice = None,
            }
            if key == Key::Byte(25) {
                return None;
            }
        }
        // Vim's reference manual, wildchar: in a macro it is a character.
        if completes && self.complete_line(false) {
            return None;
        }
        if !matches!(
            key,
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Byte(14 | 16)
        ) {
            self.prompt.recalled = None;
        }
        if self.prompt.edit(&key) {
            if self.prompt.line.is_empty() {
                self.search_start = None;
            }
            return None;
        }
        match key {
            Key::Enter | Key::Byte(10) => return Some(self.prompt.finish(kind)),
            Key::Up | Key::Down => self.prompt.recall(kind, key == Key::Up, true),
            Key::PageUp | Key::PageDown => self.prompt.recall(kind, key == Key::PageUp, false),
            Key::Byte(b @ (14 | 16)) => self.prompt.recall(kind, b == 16, false),
            Key::Byte(17 | 22) => self.prompt.wait = Some(Wait::Character(Quote::default())),
            Key::Byte(18) => self.prompt.wait = Some(Wait::Register),
            Key::Byte(11) => self.prompt.wait = Some(Wait::Pair(Pair::default())),

            ref key if *key == shift_tab && kind == b':' => {
                self.complete_line(true);
            }
            Key::Byte(b @ (1 | 4 | 12)) if kind == b':' => self.put_endings(b),
            Key::Byte(LEAVE) => self.prompt.wait = Some(Wait::Leave),
            // Ctrl-^ turns the mappings of a language on and off.
            Key::Byte(30) => match kind {
                b'/' | b'?' => self.editor.turn_language(true),
                _ => self.prompt.language = !self.prompt.language && self.editor.has_language(),
            },
            // Ctrl-]
            Key::Byte(29) => {}
            key if key == crate::scripted::SCRIPT => self.prompt.insert(b"<SNR>"),
            Key::Byte(_) => self.prompt.insert(character),
            Key::Paste(data) => {
                // A carriage return stands for the end of a line in the text.
                let line = data.strip_suffix(b"\n").unwrap_or(&data).to_vec();
                let mark = |b| if b == b'\n' { b'\r' } else { b };
                let line: Vec<u8> = line.into_iter().map(mark).collect();
                self.prompt.insert(&line);
            }
            _ => {}
        }
        None
    }

    /// A key after Ctrl-V.
    fn prompt_quote(
        &mut self,
        kind: u8,
        mut quote: Quote,
        key: Key,
        character: &[u8],
    ) -> Option<Vec<u8>> {
        if let Key::Byte(b) = key {
            if quote.digit(b) {
                if quote.full() {
                    self.prompt.insert(&quote.text().unwrap_or_default());
                } else {
                    self.prompt.wait = Some(Wait::Character(quote));
                }
                return None;
            }
        }
        if quote.given() {
            self.prompt.insert(&quote.text().unwrap_or_default());
            // The key that ends a number has its own meaning.
            return self.prompt_key(kind, key, character);
        }
        if let Some(text) = plain_key(&key, character) {
            self.prompt.insert(text);
        }
        None
    }

    /// A key after Ctrl-R: a register, or what is under the cursor.
    pub(crate) fn prompt_register(&mut self, kind: u8, key: &Key) {
        let Key::Byte(name) = *key else {
            return;
        };
        let text = match name {
            // Ctrl-R and Ctrl-O come before the name of a register.
            15 | 18 => {
                self.prompt.wait = Some(Wait::Register);
                return;
            }
            EXPRESSION if kind != EXPRESSION => {
                let col = self.prompt.before_cursor().len();
                self.outer = Some((kind, self.prompt.drop_line(), col));
                self.outer_language = std::mem::take(&mut self.prompt.language);
                self.asking = Some(EXPRESSION);
                return;
            }
            // The file that gf goes to.
            16 => {
                let name = self.under_cursor(name);
                let found = self.editor.found_in_path(&name).unwrap_or_default();
                match found.into_iter().next() {
                    Some(found) => found,
                    None => {
                        self.alert = self.editor.flag("errorbells");
                        return;
                    }
                }
            }
            1 | 6 | 12 | 23 => {
                let mut text = self.under_cursor(name);
                let before = self.prompt.before_cursor();
                let typed = before.len() - before.iter().rev().take_while(|&&b| word(b)).count();
                // A search that shows where it goes has a part of the word already.
                let typed = &before[typed..];
                if kind != b':' && name == control(b'W') && text.starts_with(typed) {
                    text.drain(..typed.len());
                }
                text
            }
            _ => match self.contents(name) {
                Ok((lines, shape)) => {
                    let mut text = lines.join(&b'\r');
                    if shape != RegisterShape::Chars {
                        text.push(b'\r');
                    }
                    text
                }
                Err(_) => return,
            },
        };
        self.prompt.insert(&text);
    }

    /// The word, the text between blanks, the name of a file, or the line under the cursor.
    fn under_cursor(&self, which: u8) -> Vec<u8> {
        let line = self.line(self.pos.row);
        let part = |b: &u8| match which {
            1 => !b.is_ascii_whitespace(),
            23 => word(*b),
            12 => true,
            _ => bu_lines::in_name(b),
        };
        let col = self.pos.col.min(line.len());
        let start = col - line[..col].iter().rev().take_while(|b| part(b)).count();
        let start = match line.get(col).is_some_and(part) {
            true => start,
            // Without one there, it is the next one.
            false => col + line[col..].iter().take_while(|b| !part(b)).count(),
        };
        let length = line[start..].iter().take_while(|b| part(b)).count();
        line[start..start + length].to_vec()
    }

    /// Start to go through the names that the last word can have. Returns false where words
    /// have no names.
    fn complete_line(&mut self, back: bool) -> bool {
        self.prompt.choice = None;
        let Some((start, endings)) = self.found_endings() else {
            return false;
        };
        let count = endings.len();
        self.prompt.choice = Some(Choice {
            start,
            typed: self.prompt.line[start..self.prompt.cursor].to_vec(),
            endings,
            selected: None,
            first: 0,
            row: false,
            parts: 0,
        });
        match count {
            0 => self.prompt.choice = None,
            1 => {
                self.prompt.step(false);
                self.prompt.choice = None;
            }
            _ if back => {
                if part(self.editor.value("wildmode"), 0).0.list {
                    self.list_endings();
                }
                self.prompt.step(true);
                self.show_row();
            }
            _ => self.next_part(),
        }
        true
    }

    /// The names that the last word can have, which a function of a script can say.
    fn found_endings(&mut self) -> Option<(usize, Vec<Ending>)> {
        let line = self.prompt.before_cursor().to_vec();
        if !self.editor.has_own_arguments(&line) {
            return self.editor.endings(&line);
        }
        let whole = self.prompt.line().to_vec();
        let mut found = None;
        let ask = |editor: &mut bu_lines::Editor| {
            found = editor.endings_asked(&line, &whole, &mut std::io::sink())?;
            Ok(())
        };
        if let Err(error) = self.run_unseen(ask) {
            self.complain(error);
        }
        // The function can have typed another line.
        found.filter(|_| self.prompt.before_cursor() == line)
    }

    /// Whether a key asks for the names that the last word can have.
    fn completes(&self, key: &Key) -> bool {
        let mut bytes = Vec::new();
        crate::typing::encode(key, &mut bytes);
        let is = |option| bu_lines::is_key(self.editor.num(option), &bytes);
        is("wildcharm") || self.expansion == 0 && is("wildchar")
    }

    /// Show the names in a row, if there is one.
    fn show_row(&mut self) {
        let row = self.editor.flag("wildmenu");
        if let Some(choice) = &mut self.prompt.choice {
            choice.row = row;
        }
    }

    /// Do what the next part of wildmode says.
    fn next_part(&mut self) {
        let wildmode = self.editor.value("wildmode").to_vec();
        let Some(choice) = &mut self.prompt.choice else {
            return;
        };
        let at = choice.parts;
        choice.parts += 1;
        let (part, again) = self::part(&wildmode, at);
        let row = choice.row;
        if part.longest && !again {
            let (start, text) = (choice.start, common(&choice.endings));
            let longer = text.len() > choice.typed.len();
            if longer {
                self.prompt.erase(start);
                self.prompt.insert(&text);
            } else if at == 0 && !part.full && !part.list {
                // Measured: where nothing is added, the key counts for the next part, if that
                // shows something.
                let next = self::part(&wildmode, 1);
                if !next.1 && (next.0.list || next.0.full && self.editor.flag("wildmenu")) {
                    return self.next_part();
                }
            }
        }
        if part.list && !again && !row {
            self.list_endings();
        }
        if part.longest || part.unselected {
            if part.full || part.unselected {
                self.show_row();
            }
        } else if part.full {
            self.prompt.step(false);
            self.show_row();
        } else if at == 0 && !part.list {
            self.prompt.step(false);
        }
    }

    /// Go through the names of the folder that has the one whose names are listed.
    fn leave_folder(&mut self) {
        let Some(choice) = &self.prompt.choice else {
            return;
        };
        let menus = self.editor.is_menu_word(self.prompt.before_cursor());
        // The names of a menu do not have their path in them, as those of files do.
        let (first, typed) = match menus {
            true => (0, &self.prompt.line[..choice.start]),
            false => (choice.start, &choice.typed[..]),
        };
        let here = &typed[..folder(typed, menus)];
        if is_folder(here, menus) {
            let name = &here[..here.len() - 1];
            let start = first + folder(name, menus);
            // The name on the line can be shorter than what was typed.
            self.prompt.select(None);
            self.prompt.erase(start);
            self.complete_line(false);
        }
    }

    /// List the names that keys go through.
    fn list_endings(&mut self) {
        if let Some(choice) = self.prompt.choice.take() {
            self.list(&choice.endings);
            self.prompt.choice = Some(choice);
        }
    }

    /// Put names in columns above the line, and the line as it is above those.
    fn list(&mut self, endings: &[Ending]) {
        let (rows, cols) = self.screen;
        let above = self.prompt.listing.take().or_else(|| self.covered.clone());
        let mut above = above.unwrap_or_else(|| self.drawn.clone());
        above.truncate(rows.saturating_sub(1));
        let line = [b":", self.prompt.line()].concat();
        above.extend(wrapped(&line, cols.max(1)));
        above.extend(columns(endings, cols.max(1)));
        let over = (above.len() + 1).saturating_sub(rows);
        above.drain(..over.min(above.len()));
        self.prompt.listing = Some(above);
        self.prompt.raised = false;
    }

    /// Ctrl-A puts all names on the line, Ctrl-L what they have in common, and Ctrl-D lists
    /// them.
    fn put_endings(&mut self, how: u8) {
        let Some((start, endings)) = self.found_endings() else {
            // Measured: where no names go, Ctrl-A and Ctrl-D are text. Names of tags go
            // after :tag, and those of keys after :map, for Ctrl-D alone.
            let line = self.prompt.before_cursor();
            let from = line.iter().position(u8::is_ascii_alphabetic);
            let line = &line[from.unwrap_or(line.len())..];
            let name = line.split(|b| !b.is_ascii_alphabetic()).next();
            let name = name.unwrap_or_default();
            let maps = name.ends_with(b"map") || name.starts_with(b"ab");
            let types = how != 12 || maps || name.starts_with(b"norm");
            if types && !name.starts_with(b"ta") && !(maps && how == 4) {
                self.prompt.insert(&[how]);
            }
            return;
        };
        if endings.is_empty() {
            return;
        }
        let text = match how {
            1 => endings
                .iter()
                .map(|e| &e.text[..])
                .collect::<Vec<_>>()
                .join(&b' '),
            12 => common(&endings),
            _ => return self.list(&endings),
        };
        if how == 1 || text.len() > self.prompt.cursor - start {
            self.prompt.erase(start);
            self.prompt.insert(&text);
        }
    }
}
