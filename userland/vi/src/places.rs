//! Going to what the text at the cursor names: a file, a declaration, a tag, or a page of
//! the manual. Vim's reference manual, editing.txt, pattern.txt, tagsrch.txt, and various.txt.
use crate::edit::{word, Result, Visual, WINDOW};
use crate::motion::{Pos, Shape};
use bu_lines::{Editor, Matches, Shows, Tags, Wanted};
use bu_screen::Key;
use std::io;

const NO_NAME: &str = "No file name under the cursor";
const NO_WORD: &str = "No identifier under the cursor";

/// Where a file is opened: here, in another window, or on another page.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Where {
    Here,
    Window,
    Page,
}

/// A character that can be in a word, with those that are not ASCII.
fn part(b: &u8) -> bool {
    word(*b) || !b.is_ascii()
}

/// The number after a name, for a line: "name:3", "name 3", "name (3)", or "name line 3".
fn line_after(rest: &[u8]) -> Option<usize> {
    let rest = rest.trim_ascii_start();
    let rest = match rest.strip_prefix(b"line ") {
        Some(rest) => rest,
        None => {
            let other = rest
                .first()
                .is_some_and(|b| !bu_lines::in_name(b) && !b.is_ascii_digit());
            &rest[usize::from(other)..]
        }
    };
    let rest = rest.trim_ascii_start();
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()
}

/// Whether a line starts as a comment does, or an item of a list: the marks that Vim's option
/// comments has when nothing sets it.
fn is_remark(line: &[u8]) -> bool {
    let after = |rest: &[u8]| rest.first().is_none_or(u8::is_ascii_whitespace);
    match line.trim_ascii_start() {
        [b'/', b'/' | b'*', ..] | [b'*', b'/', ..] | [b'%' | b'>', ..] => true,
        [b'*' | b'#' | b'-', rest @ ..] => after(rest),
        line => line.starts_with(b"XCOMM"),
    }
}

/// The parts of a line that are code, and not a comment or a string. Measured in Vim: only
/// what is on the line itself counts.
fn code(line: &[u8]) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let (mut at, mut start) = (0, 0);
    while at < line.len() {
        let rest = &line[at..];
        let end = match rest {
            [b'/', b'/', ..] => None,
            [b'/', b'*', ..] => {
                let close = rest[2..].windows(2).position(|two| two == b"*/");
                close.map(|close| close + 4)
            }
            [quote @ (b'"' | b'\''), ..] => {
                let mut end = 1;
                while end < rest.len() && rest[end] != *quote {
                    end += 1 + usize::from(rest[end] == b'\\');
                }
                (end < rest.len()).then_some(end + 1)
            }
            _ => {
                at += 1;
                continue;
            }
        };
        parts.push((start, at));
        let Some(end) = end else {
            return parts;
        };
        at += end;
        start = at;
    }
    parts.push((start, line.len()));
    parts
}

pub(crate) const ONE_LINE: &str = "Only one line can be selected for this";

impl Visual {
    /// The word at the cursor, or the next one on the line.
    fn identifier(&self) -> Result<Vec<u8>> {
        let line = self.line(self.pos.row);
        let col = self.pos.col.min(line.len());
        let there = line.get(col).is_some_and(part);
        let start = match there {
            true => col - line[..col].iter().rev().take_while(|b| part(b)).count(),
            false => col + line[col..].iter().take_while(|b| !part(b)).count(),
        };
        let length = line[start..].iter().take_while(|b| part(b)).count();
        match length {
            0 => Err(NO_WORD),
            _ => Ok(line[start..start + length].to_vec()),
        }
    }

    /// The selected text, if it is on one line, and the whole line with V. The selection ends.
    fn take_selected(&mut self) -> Result<Option<Vec<u8>>> {
        let Some((anchor, shape)) = self.anchor else {
            return Ok(None);
        };
        let (from, to) = (anchor.min(self.pos), anchor.max(self.pos));
        if from.row != to.row {
            return Err(ONE_LINE);
        }
        if shape == Shape::Lines {
            self.unselect();
            return Ok(Some(self.line(from.row).to_vec()));
        }
        let to = self.selection_end(to);
        let text = match to.row == from.row {
            true => self.line(from.row)[from.col..to.col].to_vec(),
            false => self.line(from.row)[from.col..].to_vec(),
        };
        self.unselect();
        Ok(Some(text))
    }

    /// The place of what is selected, in one line, and where it ends there.
    pub(crate) fn selected_in_line(&mut self) -> Result<Option<(Pos, usize)>> {
        let Some((anchor, shape)) = self.anchor else {
            return Ok(None);
        };
        let from = match shape {
            Shape::Lines => Pos::new(anchor.min(self.pos).row, 0),
            _ => anchor.min(self.pos),
        };
        let length = self.take_selected()?.map_or(0, |text| text.len());
        Ok(Some((from, from.col + length)))
    }

    /// Run a command of ex for a key: it leaves no text of its own on the message line.
    fn run_for_key(&mut self, line: &[u8], out: &mut dyn io::Write) -> Result<()> {
        let before = std::mem::take(&mut self.message);
        let last = self.editor.last_command().to_vec();
        let result = self.ex(line, out);
        self.editor.remember_command(&last);
        if self.message == [b":", line].concat() {
            self.message = before;
            self.said = false;
        }
        result
    }

    /// gf, and with `numbered` gF, which goes to the line that is named after the file.
    pub(crate) fn open_named(
        &mut self,
        place: Where,
        numbered: bool,
        count: usize,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        let mut row = None;
        let name = match self.take_selected()? {
            // Measured: the indent of a whole line is not a part of the name.
            Some(name) => name.trim_ascii_start().to_vec(),
            None => {
                let line = self.line(self.pos.row);
                let col = self.pos.col.min(line.len());
                let part = bu_lines::in_name;
                let start = match line.get(col).is_some_and(part) {
                    true => col - line[..col].iter().rev().take_while(|b| part(b)).count(),
                    false => col + line[col..].iter().take_while(|b| !part(b)).count(),
                };
                let length = line[start..].iter().take_while(|b| part(b)).count();
                let name = &line[start..start + length];
                if numbered {
                    row = line_after(&line[start + length..]);
                }
                name.to_vec()
            }
        };
        if name.is_empty() {
            return Err(NO_NAME);
        }
        let mut found = self.editor.found_with_endings(&name)?;
        if let Some(other) = self.editor.include_asked(&name, found.is_empty())? {
            found = self.editor.found_with_endings(&other)?;
        }
        if found.is_empty() {
            // What is said around a name can end with one of these.
            let shorter = name.trim_ascii_end();
            let marks = shorter.iter().rev().take_while(|b| b".,:;!".contains(b));
            let length = shorter.len() - marks.count();
            if (1..name.len()).contains(&length) {
                found = self.editor.found_with_endings(&name[..length])?;
            }
        }
        if found.len() < count.max(1) {
            let why = match found.len() {
                0 => "Cannot find the name in path",
                _ => "No more such files in path",
            };
            return Err(self.editor.blame(&name, why));
        }
        let name = Editor::escaped(&found.swap_remove(count.max(1) - 1));
        let command: &[u8] = match place {
            Where::Here => b"edit ",
            Where::Window => b"split ",
            Where::Page => b"tabedit ",
        };
        let row = row.map_or(String::new(), |row| format!("+{row} "));
        let result = self.run_for_key(&[command, row.as_bytes(), &name].concat(), out);
        result.map_err(|error| match error {
            bu_lines::MODIFIED => "No write since last change",
            error => error,
        })
    }

    /// gd goes to where the word at the cursor is declared in this function, and gD to the
    /// first place in the file, past comments and strings.
    pub(crate) fn declaration(&mut self, local: bool) -> Result<(Pos, Shape)> {
        let name = self.identifier()?;
        let found = self.declared(&name, local, true)?;
        // n goes on to the other places.
        let pattern = [&br"\V\<"[..], &name, br"\>"].concat();
        self.editor.pattern(&pattern, None)?;
        self.backward = false;
        self.offset = Default::default();
        self.unlit = false;
        Ok(found)
    }
    /// Where a name is declared, or the place of the cursor. Measured: for searchdecl() the
    /// very first character of the text does not start one.
    pub(crate) fn declared(
        &mut self,
        name: &[u8],
        local: bool,
        whole: bool,
    ) -> Result<(Pos, Shape)> {
        let (mut first, mut body) = (1, 1);
        if local {
            let starts = |row: &usize| self.line(*row).starts_with(b"{");
            if let Some(start) = (1..self.pos.row).rev().find(starts) {
                let blank = |row: &usize| self.line(*row).is_empty();
                (first, body) = ((1..start).rev().find(blank).unwrap_or(1), start);
            }
        }
        // Measured: the case counts as the option ignorecase says, whatever smartcase is.
        let icase = self.editor.flag("ignorecase");
        let same = |text: &[u8]| match icase {
            true => text.eq_ignore_ascii_case(name),
            false => text == name,
        };
        // Measured: above the body of the function it is the last place, as the types of the
        // arguments can come after their names there, but a string or a comment after code
        // with the word ends that. Without a place on the lines above, the cursor stays.
        let mut found = None;
        let mut remark = false;
        'rows: for row in first..self.pos.row {
            let line = self.line(row);
            let mut parts = None;
            // Measured: a word at the very start of the line after a remark is passed over.
            let mut at = usize::from(std::mem::take(&mut remark)).min(line.len());
            while let Some(next) = line[at..].windows(name.len()).position(same) {
                let col = at + next;
                at = col + name.len();
                if !whole && (row, col) == (1, 0) {
                    continue;
                }
                let apart = |b: Option<&u8>| !b.is_some_and(part);
                if !apart(col.checked_sub(1).map(|at| &line[at])) || !apart(line.get(at)) {
                    continue;
                }
                if is_remark(line) {
                    remark = true;
                    continue 'rows;
                }
                let parts = parts.get_or_insert_with(|| code(line));
                let counts = parts.iter().any(|&(start, end)| start <= col && col < end);
                if counts && (row < body || found.is_none()) {
                    found = Some(Pos::new(row, col));
                }
                if found.is_some() && (!counts || row >= body) {
                    break 'rows;
                }
            }
        }
        Ok((found.unwrap_or(self.pos), Shape::Exclusive))
    }

    /// Ctrl-] goes to the tag that the word at the cursor names, and Ctrl-T back.
    pub(crate) fn tag_key(
        &mut self,
        what: Tags,
        count: usize,
        shows: Shows,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        let n = count.max(1);
        if what == Tags::Back {
            return self.run_for_key(format!("{n}pop").as_bytes(), out);
        }
        let name = match self.take_selected()? {
            Some(name) => name.trim_ascii().to_vec(),
            None => self.identifier()?,
        };
        self.go_by(|editor| editor.find_tag(&name, what, n, shows, out))
    }
    /// Ctrl-W } and Ctrl-W g } show the word at the cursor as a tag in the preview window, which
    /// the count makes so many rows high.
    pub(crate) fn preview_key(
        &mut self,
        what: Tags,
        count: usize,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        self.editor.preview_height = (count > 0).then_some(count);
        let result = self.tag_key(what, 1, Shows::Preview, out);
        if !self.editor.picks() {
            self.editor.preview_height = None;
        }
        result
    }

    /// The keys after [ and ] that look for the word at the cursor in the files that this one
    /// includes, or for its definition. Returns the place in this text that one leads to.
    pub(crate) fn include_key(
        &mut self,
        (prefix, key): (u8, u8),
        count: usize,
        out: &mut dyn io::Write,
    ) -> Result<Option<Pos>> {
        let word = self.identifier()?;
        let what = match key {
            _ if prefix == WINDOW => Matches::Split,
            b'i' | b'd' => Matches::Show,
            b'I' | b'D' => Matches::List,
            _ => Matches::Go,
        };
        let last = self.editor.buffer.len();
        let wanted = Wanted {
            text: &word,
            whole: true,
            pattern: false,
            defined: matches!(key, b'd' | b'D' | 4),
            all: count > 0 || what == Matches::List,
            which: count.max(1),
            rows: match prefix {
                b']' => ((self.pos.row + 1).min(last), last),
                _ => (1, last),
            },
        };
        let mut place = None;
        let look = |editor: &mut Editor| {
            place = editor.seek_included(what, &wanted, false, out)?;
            Ok(())
        };
        match what {
            Matches::Show | Matches::List => {
                self.run_unseen(look)?;
                self.found = self.said;
            }
            _ => self.go_by(look)?,
        }
        Ok(place.map(|(row, col)| Pos::new(row, col)))
    }

    /// Run what may lead to another place or to another file.
    fn go_by(&mut self, run: impl FnOnce(&mut Editor) -> Result<()>) -> Result<()> {
        self.locate();
        let old = (self.editor.buffer.current(), self.editor.buffer.revision());
        let start = self.keep_spot(self.pos);
        let result = self.run_command(run);
        let note = self.editor.take_note();
        if result.is_ok() && !note.is_empty() {
            self.tell(note);
        }
        let loaded = self.editor.loaded;
        self.arrive(old);
        if result.is_ok() && !loaded {
            self.context(self.find_spot(start));
        }
        result
    }

    /// A key for the number that a list asks for.
    pub(crate) fn pick_key(&mut self, key: &Key, out: &mut dyn io::Write) -> Result<()> {
        let number = match key {
            Key::Byte(b @ b'0'..=b'9') => {
                self.picked.push(char::from(*b));
                return Ok(());
            }
            Key::Backspace | Key::Byte(8 | 127) => {
                self.picked.pop();
                return Ok(());
            }
            Key::Enter => Some(self.picked.parse().unwrap_or(0)),
            Key::Byte(b'q') | Key::Escape => Some(0),
            Key::Byte(3) => None,
            _ => return Ok(()),
        };
        self.pick(number, out)
    }
    /// Take the number of a line for the list, or 0 for none of them, or nothing to give up
    /// what comes after it too.
    pub(crate) fn pick(&mut self, number: Option<usize>, out: &mut dyn io::Write) -> Result<()> {
        self.picked.clear();
        self.pager = None;
        self.unsay();
        self.follow(self.pos);
        self.take_aim();
        let result = self.go_by(|editor| editor.pick(number, out));
        self.note_hint();
        self.editor.opened();
        self.fit();
        result
    }

    /// K runs the program of the option keywordprg for the word at the cursor.
    pub(crate) fn open_manual(&mut self, count: usize, out: &mut dyn io::Write) -> Result<()> {
        let program = self.editor.value("keywordprg").to_vec();
        let name = match self.take_selected()? {
            Some(name) => name,
            None => self.identifier()?,
        };
        if program.is_empty() || self.editor.value("buftype") == b"help" || program == b":help" {
            // What comes after a bar in the text would be a command.
            let bar = |b: &u8| matches!(b, b'|' | b'\n' | b'\r');
            let mut parts = name.split(bar).filter(|part| !part.is_empty());
            let name = parts.next().unwrap_or(b"bar");
            return self.ex(&[b"help ", name].concat(), out);
        }
        if program.starts_with(b":") {
            // A command of ex, with the count in front of the word.
            let count = match count {
                0 => String::new(),
                count => format!("{count} "),
            };
            let name = bu_lines::name_escaped(&name);
            return self.ex(
                &[&program[1..], b" ", count.as_bytes(), &name].concat(),
                out,
            );
        }
        let mut quoted = b"'".to_vec();
        for &b in &name {
            match b {
                b'\'' => quoted.extend(br"'\''"),
                // These would stand for a name or for the last command.
                b'!' | b'%' | b'#' => quoted.extend([b'\\', b]),
                _ => quoted.push(b),
            }
        }
        quoted.push(b'\'');
        let count = match count {
            0 => String::new(),
            count => format!("{count} "),
        };
        let line = [b"!", &program[..], b" ", count.as_bytes(), &quoted].concat();
        self.ex(&line, out)
    }
}
