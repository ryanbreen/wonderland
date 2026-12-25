//! The line that a colon or a search is typed on. Vim's reference manual, cmdline.txt:
//! cmdline-editing, cmdline-history, and cmdline-completion.
use crate::{
    digraph::{Pair, Taken},
    display::{one_row, PLAIN},
    edit::{control, word, Visual, TEXT},
    insert::{plain_key, Quote},
    motion::{next, prev},
};
use bu_bytes::ByteSlice;
use bu_lines::{Ending, RegisterShape};
use bu_screen::Key;

/// How many lines a history keeps.
const KEPT: usize = 200;

#[derive(Default)]
pub struct Prompt {
    line: Vec<u8>,
    cursor: usize,
    /// The lines of colons, and those of searches, the last one at the end.
    histories: [Vec<Vec<u8>>; 2],
    /// Which line of a history shows, and what was typed.
    recalled: Option<(usize, Vec<u8>)>,
    wait: Option<Wait>,
    choice: Option<Choice>,
    /// The names that Ctrl-D wrote, with the lines above them.
    pub(crate) listing: Option<Vec<Vec<u8>>>,
}

/// What the next key goes to.
enum Wait {
    /// Ctrl-V: the line takes it as it is.
    Character(Quote),
    /// Ctrl-K: it is one of two characters that stand for another one.
    Pair(Pair),
    /// Ctrl-R: it names a register.
    Register,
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
    /// The sign of the key that the next one belongs to.
    pub(crate) fn waiting(&self) -> &[u8] {
        match &self.wait {
            Some(Wait::Character(_)) => b"^",
            Some(Wait::Pair(pair)) => pair.sign(),
            Some(Wait::Register) => b"\"",
            None => b"",
        }
    }
    pub(crate) fn insert(&mut self, text: &[u8]) {
        self.line
            .splice(self.cursor..self.cursor, text.iter().copied());
        self.cursor += text.len();
    }
    /// The lines of a kind that were typed, the last one at the end.
    pub(crate) fn history(&self, kind: u8) -> &[Vec<u8>] {
        &self.histories[usize::from(kind != b':')]
    }
    /// Keep a line in the history of its kind.
    pub(crate) fn remember(&mut self, kind: u8, line: &[u8]) {
        let history = &mut self.histories[usize::from(kind != b':')];
        history.retain(|old| old != line);
        history.push(line.to_vec());
        let over = history.len().saturating_sub(KEPT);
        history.drain(..over);
    }
    /// Edit a line, from a column on.
    pub(crate) fn start(&mut self, line: Vec<u8>, col: usize) {
        self.cursor = col.min(line.len());
        self.line = line;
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
        line
    }
    pub(crate) fn erase(&mut self, start: usize) {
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
        let history = &self.histories[usize::from(kind != b':')];
        let count = history.len();
        let (at, typed) = match self.recalled.take() {
            Some((at, typed)) => (at, typed),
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
    fn edit(&mut self, key: &Key) -> bool {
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
    fn select(&mut self, selected: Option<usize>) {
        let Some(choice) = &mut self.choice else {
            return;
        };
        choice.selected = selected;
        let text = selected.map_or(&choice.typed, |at| &choice.endings[at].text);
        self.line
            .splice(choice.start..self.cursor, text.iter().copied());
        self.cursor = choice.start + text.len();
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
    pub(crate) fn names(&mut self, cols: usize) -> Option<Vec<u8>> {
        let choice = self.choice.as_mut()?;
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
        let mut row = b"\x1b[1;7m".to_vec();
        let mut used = 0;
        let mut put = |row: &mut Vec<u8>, text: &[u8]| {
            let text = one_row(text, 0, cols.saturating_sub(used));
            used += PLAIN.width(&text);
            row.extend(text);
        };
        if choice.first > 0 {
            put(&mut row, b"< ");
        }
        for at in choice.first..=end {
            let name = &choice.endings[at].name;
            if choice.selected == Some(at) {
                row.extend(b"\x1b[27m");
                put(&mut row, name);
                row.extend(b"\x1b[7m");
            } else {
                put(&mut row, name);
            }
            put(&mut row, b"  ");
        }
        if end + 1 < choice.endings.len() {
            put(&mut row, b">");
        }
        row.resize(row.len() + cols.saturating_sub(used), b' ');
        row.extend(b"\x1b[22;27m");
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
            };
        }
        let shift_tab = Key::Modified(Box::new(Key::Byte(b'\t')), 1);
        if self.prompt.choice.is_some() {
            let row = self.editor.flag("wildmenu");
            let back = match key {
                Key::Byte(b'\t' | 14) => Some(false),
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
                    if self.prompt.before_cursor().ends_with(b"/") {
                        self.complete_line(false);
                    }
                    return None;
                }
                Key::Byte(5) => {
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
        if !matches!(
            key,
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Byte(14 | 16)
        ) {
            self.prompt.recalled = None;
        }
        if self.prompt.edit(&key) {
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
            Key::Byte(b'\t') if kind == b':' => {
                // Vim's reference manual, wildchar: in a macro it is a character.
                if self.expansion > 0 || !self.complete_line(false) {
                    self.prompt.insert(b"\t");
                }
            }
            ref key if *key == shift_tab && kind == b':' => {
                self.complete_line(true);
            }
            Key::Byte(b @ (1 | 4 | 12)) if kind == b':' => self.put_endings(b),
            // Ctrl-G, Ctrl-L, Ctrl-T, Ctrl-\, Ctrl-], and Ctrl-^
            Key::Byte(7 | 12 | 20 | 28 | 29 | 30) => {}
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
    fn prompt_register(&mut self, kind: u8, key: &Key) {
        let Key::Byte(name) = *key else {
            return;
        };
        let text = match name {
            // Ctrl-R and Ctrl-O come before the name of a register.
            15 | 18 => {
                self.prompt.wait = Some(Wait::Register);
                return;
            }
            1 | 6 | 12 | 16 | 23 => {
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
        let Some((start, endings)) = self.editor.endings(self.prompt.before_cursor()) else {
            return false;
        };
        let count = endings.len();
        self.prompt.choice = Some(Choice {
            start,
            typed: self.prompt.line[start..self.prompt.cursor].to_vec(),
            endings,
            selected: None,
            first: 0,
        });
        if count > 0 {
            self.prompt.step(back);
        }
        if count < 2 {
            self.prompt.choice = None;
        }
        true
    }

    /// Go through the names of the folder that has the one whose names are listed.
    fn leave_folder(&mut self) {
        let Some(choice) = &self.prompt.choice else {
            return;
        };
        let folder = |path: &[u8]| path.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1);
        let here = &choice.typed[..folder(&choice.typed)];
        if let Some(name) = here.strip_suffix(b"/") {
            let start = choice.start + folder(name);
            // The name on the line can be shorter than what was typed.
            self.prompt.select(None);
            self.prompt.erase(start);
            self.complete_line(false);
        }
    }

    /// Ctrl-A puts all names on the line, Ctrl-L what they have in common, and Ctrl-D lists
    /// them.
    fn put_endings(&mut self, how: u8) {
        let found = self.editor.endings(self.prompt.before_cursor());
        let Some((start, endings)) = found.filter(|(_, endings)| !endings.is_empty()) else {
            return;
        };
        let text = match how {
            1 => endings
                .iter()
                .map(|e| &e.text[..])
                .collect::<Vec<_>>()
                .join(&b' '),
            12 => common(&endings),
            _ => {
                let (rows, cols) = self.screen;
                let above = self.prompt.listing.take().or_else(|| self.covered.clone());
                let mut above = above.unwrap_or_else(|| self.drawn.clone());
                above.truncate(rows.saturating_sub(1));
                let line = [b":", self.prompt.line()].concat();
                let wide = PLAIN.width(&line).div_ceil(cols.max(1));
                above.extend((0..wide).map(|row| one_row(&line, row * cols, cols)));
                above.extend(columns(&endings, cols.max(1)));
                let over = (above.len() + 1).saturating_sub(rows);
                above.drain(..over);
                self.prompt.listing = Some(above);
                return;
            }
        };
        if how == 1 || text.len() > self.prompt.cursor - start {
            self.prompt.erase(start);
            self.prompt.insert(&text);
        }
    }
}
