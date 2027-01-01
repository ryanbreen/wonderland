//! What the names between < and > stand for: the text at the cursor, the file of an event, and
//! the script that runs. Vim's reference manual, cmdline.txt, :<cword>.
use super::{classes::is_word, in_name, Editor, Result};

pub(crate) const NO_FILE: &str = "No file of an event for <afile>";
pub(crate) const NO_MATCH: &str = "No match of an event for <amatch>";
const NO_SCRIPT: &str = "No script runs that this name could mean";
pub(crate) const NO_BUFFER: &str = "No buffer of an event for <abuf>";
/// The names, and whether the changes of % can come after each.
const NAMES: [(&[u8], bool); 12] = [
    (b"cword>", false),
    (b"cWORD>", false),
    (b"cexpr>", false),
    (b"cfile>", true),
    (b"afile>", true),
    (b"amatch>", true),
    (b"abuf>", false),
    (b"sfile>", true),
    (b"script>", true),
    (b"stack>", false),
    (b"slnum>", false),
    (b"sflnum>", false),
];

/// The run of characters of a kind at a place, or else the next one on the line.
fn run_at(line: &[u8], col: usize, part: fn(&u8) -> bool) -> (usize, usize) {
    let col = col.min(line.len());
    let start = match line.get(col).is_some_and(part) {
        true => col - line[..col].iter().rev().take_while(|b| part(b)).count(),
        false => col + line[col..].iter().take_while(|b| !part(b)).count(),
    };
    let length = line[start..].iter().take_while(|b| part(b)).count();
    (start, start + length)
}

/// The word at a place or after it, or without one the signs there.
fn word_at(line: &[u8], col: usize) -> (usize, usize) {
    let word = run_at(line, col, |b| is_word(*b));
    match word.0 < word.1 {
        true => word,
        false => run_at(line, col, |b| !is_word(*b) && !b.is_ascii_whitespace()),
    }
}

/// Measured: what the word at a place is a part of, as far as ".", "->", and "[...]" in front
/// of it go, and with the cursor on a "]" what this ends.
fn expression_at(line: &[u8], col: usize) -> (usize, usize) {
    let word_before = |end: usize| {
        let part = line[..end].iter().rev().take_while(|b| is_word(**b));
        end - part.count()
    };
    // What ends in front of a place: a word, or something in brackets after one.
    let ends_at = |end: usize| {
        let mut at = end;
        while at > 0 && line[at - 1] == b']' {
            let mut depth = 0;
            at = line[..at].iter().rposition(|b| {
                depth += i32::from(*b == b']') - i32::from(*b == b'[');
                depth == 0
            })?;
        }
        let start = word_before(at);
        (start < at).then_some(start)
    };
    let (mut start, mut end) = word_at(line, col);
    if line.get(col) == Some(&b']') {
        (start, end) = ends_at(col + 1).map_or((start, end), |start| (start, col + 1));
    }
    loop {
        let before = match line[..start] {
            [.., b'-', b'>'] => start - 2,
            [.., b'.'] => start - 1,
            _ => return (start, end),
        };
        match ends_at(before) {
            Some(next) => start = next,
            None => return (start, end),
        }
    }
}

/// The name of a file at a place or after it, or an address with its "://".
fn file_at(line: &[u8], col: usize) -> (usize, usize) {
    let (mut start, mut end) = run_at(line, col, in_name);
    let scheme = |at: usize| line.get(at..).is_some_and(|rest| rest.starts_with(b"://"));
    let inside = start > 0 && scheme(start - 1);
    if inside {
        let before = line[..start - 1].iter().rev().take_while(|b| in_name(b));
        start -= 1 + before.count();
    }
    if inside || scheme(end) {
        let part = |b: &&u8| in_name(b) || b":?&".contains(*b);
        end += line[end..].iter().take_while(part).count();
    }
    // Measured: what is said around a name can end with one of these.
    if end - start > 1 && b".,:;!".contains(&line[end - 1]) {
        end -= 1;
    }
    (start, end)
}

/// What popup_create() calls a word, a WORD, or an expression.
pub(crate) fn part_at(name: &[u8], line: &[u8], col: usize) -> (usize, usize) {
    match name {
        b"word" => word_at(line, col),
        b"WORD" => run_at(line, col, |b| !b.is_ascii_whitespace()),
        _ => expression_at(line, col),
    }
}

impl Editor {
    /// Whether one of the names starts after a <.
    pub(crate) fn is_special(rest: &[u8]) -> bool {
        NAMES.iter().any(|(name, _)| rest.starts_with(name))
    }
    /// What the name after a < stands for, and whether the changes of % can come after it.
    pub(crate) fn special(&self, rest: &mut &[u8]) -> Result<(Vec<u8>, bool)> {
        let known = NAMES.iter().find(|(name, _)| rest.starts_with(name));
        let (name, changes) = *known.ok_or("Invalid argument")?;
        *rest = &rest[name.len()..];
        let line = self.buffer.line(self.buffer.dot).unwrap_or_default();
        let at_cursor = |find: fn(&[u8], usize) -> (usize, usize), none| {
            let (start, end) = find(line, self.cursor);
            match start < end {
                true => Ok(line[start..end].to_vec()),
                false => Err(none),
            }
        };
        const NO_STRING: &str = "No string under the cursor";
        let event = |value: &Option<Vec<u8>>, none| value.clone().ok_or(none);
        let script = self.sources.last();
        let text = match name {
            b"cword>" => at_cursor(word_at, NO_STRING)?,
            b"cWORD>" => {
                let find = |line: &[u8], col| run_at(line, col, |b| !b.is_ascii_whitespace());
                at_cursor(find, NO_STRING)?
            }
            b"cexpr>" => at_cursor(expression_at, NO_STRING)?,
            b"cfile>" => at_cursor(file_at, "No file name under the cursor")?,
            b"afile>" => event(&self.events.file, NO_FILE)?,
            b"amatch>" => event(&self.events.about, NO_MATCH)?,
            b"abuf>" => {
                let number = self.events.file.as_ref();
                let number = number.map(|_| match self.events.number {
                    0 => String::new(),
                    number => number.to_string(),
                });
                number.ok_or(NO_BUFFER)?.into_bytes()
            }
            _ => {
                let source = script.ok_or(NO_SCRIPT)?;
                match (name, &source.file, source.row) {
                    // Measured: the command of an event has no line, and its file is the one
                    // that has the command.
                    (b"sfile>", None, _) if self.sources.iter().any(|s| s.function) => self.trace(),
                    (b"sfile>", ..) if source.function => self.trace(),
                    (b"script>", ..) if source.function => {
                        let file = self.script.checked_sub(1);
                        let file = file.and_then(|at| self.scripts.get(at));
                        file.ok_or(NO_SCRIPT)?.clone()
                    }
                    (b"stack>", _, 0) => self.trace(),
                    (b"stack>", _, row) => [self.trace(), format!("[{row}]").into_bytes()].concat(),
                    (b"sfile>" | b"script>", Some(file), _) => file.clone(),
                    // Measured: a variable such as VIMINIT has only this name.
                    (b"sfile>", None, 1..) => source.name.to_vec(),
                    (b"sfile>" | b"script>", None, _) => return Err(NO_SCRIPT),
                    (_, _, row) => row.to_string().into_bytes(),
                }
            }
        };
        Ok((text, changes))
    }
}
