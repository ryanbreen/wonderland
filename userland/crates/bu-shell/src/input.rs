//! Script text, read one line at a time so that a command runs before the
//! shell reads the next one.
use crate::{ast::Bytes, parser::Dialect};
use bu_bytes::find_byte;
use std::{
    collections::{HashMap, VecDeque},
    io,
};

/// What the parser needs from the shell.
pub trait Host {
    fn dialect(&self) -> Dialect;
    /// Whether there are aliases at all.
    fn has_aliases(&self) -> bool;
    fn alias(&self, name: &[u8]) -> Option<Bytes>;
    /// Read the next line of standard input. `first` is false inside a
    /// command, for the secondary prompt, and `starts` is whether no line of
    /// the same entry of the history came before. An editor can give several
    /// lines.
    fn read_line(&mut self, first: bool, starts: bool) -> io::Result<Option<Bytes>>;
    /// Read the next line of the script file that is running.
    fn read_script(&mut self, starts: bool) -> io::Result<Option<Bytes>>;
    /// Add the next line of that file, and report whether there was one. The result is none if
    /// the shell wants to have the line first.
    fn add_script(&mut self, _to: &mut Bytes) -> Option<io::Result<bool>> {
        None
    }
    /// Take a line of a text whose commands run. Without a result, none of it is left.
    fn text_line(&mut self, _starts: bool, line: Bytes) -> Option<Bytes> {
        Some(line)
    }
    /// A line of commands that `fc` runs again.
    fn repeat_line(&mut self, starts: bool, line: &[u8]);
    /// Show each line of input for `set -v`.
    fn line_read(&mut self, line: &[u8]);
    /// Whether these lines are one command of the history.
    fn is_saved(&self, lines: &[u8]) -> bool;
    fn warn(&mut self, line: usize, message: &[u8]);
    /// The text of `$"..."`, for `Dialect::lists`.
    fn found_string(&mut self, _line: usize, _text: &[u8]) {}
    /// Whether another level of nesting fits on the stack.
    fn deep(&self) -> bool;
}

enum Source {
    Text {
        data: Bytes,
        next: usize,
    },
    /// Text that is not lines, as a prompt.
    Fragment(Option<Bytes>),
    Stdin,
    Script,
}

/// An alias whose replacement the parser is still reading.
#[derive(Clone)]
struct Active {
    name: Bytes,
    end: usize,
}

/// A place to read again from.
pub struct Mark {
    pos: usize,
    line: usize,
    aliases: Vec<Active>,
    next_alias: Option<usize>,
    /// The length of `splices` then, and of `strings`.
    splices: usize,
    strings: usize,
    listed: usize,
}

/// A replacement in the text, to undo.
struct Splice {
    at: usize,
    len: usize,
    old: Bytes,
}

pub struct Input {
    source: Source,
    buf: Bytes,
    pub pos: usize,
    pub line: usize,
    eof: bool,
    /// Why the input ended, if that was not its end.
    pub failed: Option<io::Error>,
    /// Whether a command from here has run or failed, and so set the status.
    pub ran: bool,
    /// Whether a backslash that ends the text has no meaning, which is so in
    /// a script and the standard input of bash.
    pub lone_ends: bool,
    /// Whether these are the commands that the shell was started for.
    pub own: bool,
    /// Whether these lines go in the history of bash, which `set -o history` in them changes.
    pub kept: bool,
    /// Whether the lines of this text are commands that run.
    pub runs: bool,
    /// Whether the last line can lack its newline.
    pub exact: bool,
    /// Whether the text ended in such a backslash.
    pub cut: bool,
    /// Text that the shell has shown for `set -v` already.
    seen: bool,
    /// Commands from `fc`, which go in the history like typed ones.
    pub again: bool,
    /// The commands of several lines that this text had before an edit.
    saved: Vec<Bytes>,
    /// Lines that came with the last one, which the parser has not read. In
    /// text from `fc` they are the rest of a saved command.
    ahead: VecDeque<Bytes>,
    /// Whether the command that is being read starts with a saved one. It is
    /// one command again or an error, since the rest of its lines can be the
    /// text of a here-document.
    whole: bool,
    /// The lines of the command that is being read, for the history. An alias
    /// can make several commands of them.
    pub entry: Bytes,
    aliases: Vec<Active>,
    /// Where an alias value ending in a blank ends. The word there can be an
    /// alias too.
    next_alias: Option<usize>,
    /// Marks that can still be returned to, and the replacements since the
    /// first of them.
    marks: usize,
    splices: Vec<Splice>,
    /// How many times text before the end changed or left.
    changes: usize,
    /// How much text this command has taken from the source.
    taken: usize,
    /// Whether each `$((` of this command, by its place in the source, starts
    /// an arithmetic expansion.
    pub arithmetic: HashMap<usize, bool>,
    /// The strings for `bash -D` that were found, each with its line, and
    /// where the last one ends.
    pub strings: Vec<(usize, Bytes)>,
    pub listed: usize,
    /// How much text at the end is not to be read yet, if some of it is not.
    held: Option<usize>,
    /// Where the last here-document without its end was, for its warning.
    warned: usize,
}

impl Input {
    fn new(source: Source, line: usize) -> Self {
        Self {
            source,
            buf: Vec::new(),
            pos: 0,
            line,
            eof: false,
            failed: None,
            ran: false,
            lone_ends: false,
            own: false,
            kept: false,
            runs: false,
            exact: false,
            cut: false,
            seen: false,
            again: false,
            saved: Vec::new(),
            ahead: VecDeque::new(),
            whole: false,
            entry: Vec::new(),
            aliases: Vec::new(),
            next_alias: None,
            marks: 0,
            splices: Vec::new(),
            changes: 0,
            taken: 0,
            arithmetic: HashMap::new(),
            strings: Vec::new(),
            listed: 0,
            held: None,
            warned: 0,
        }
    }
    pub fn text(data: Bytes, line: usize) -> Self {
        Self::new(Source::Text { data, next: 0 }, line)
    }
    /// Part of other input, such as a here-document.
    pub fn inner(data: Bytes, line: usize) -> Self {
        Self {
            seen: true,
            ..Self::text(data, line)
        }
    }
    /// Commands from the history, for `fc`. Each of `saved` is one command
    /// where it still stands in the text.
    pub fn again(data: Bytes, saved: Vec<Bytes>, line: usize) -> Self {
        Self {
            again: true,
            saved,
            ..Self::text(data, line)
        }
    }
    pub fn fragment(data: Bytes, line: usize) -> Self {
        Self::new(Source::Fragment(Some(data)), line)
    }
    /// Standard input, whose next line has this number.
    pub fn stdin(line: usize) -> Self {
        Self::new(Source::Stdin, line)
    }
    pub fn script() -> Self {
        Self::new(Source::Script, 1)
    }
    pub fn is_text(&self) -> bool {
        matches!(self.source, Source::Text { .. })
    }
    pub fn is_stdin(&self) -> bool {
        matches!(self.source, Source::Stdin)
    }

    /// Forget the previous command's text.
    pub fn start_command(&mut self) {
        self.changes += 1;
        self.buf.drain(..self.pos);
        self.pos = 0;
        if self.buf.is_empty() {
            self.entry.clear();
            self.whole = false;
        }
        self.aliases.clear();
        self.next_alias = None;
        self.taken = self.buf.len();
        self.arithmetic.clear();
        self.listed = 0;
        self.warned = 0;
    }

    /// Remember this place. `keep` or `rewind` must follow.
    pub fn mark(&mut self) -> Mark {
        self.marks += 1;
        Mark {
            pos: self.pos,
            line: self.line,
            aliases: self.aliases.clone(),
            next_alias: self.next_alias,
            splices: self.splices.len(),
            strings: self.strings.len(),
            listed: self.listed,
        }
    }

    /// Go on from here, so the mark is not needed.
    pub fn keep(&mut self, _: Mark) {
        self.marks -= 1;
        if self.marks == 0 {
            self.splices.clear();
        }
    }

    /// Go back to a mark, with the text as it was there.
    pub fn rewind(&mut self, mark: Mark) {
        self.changes += 1;
        for splice in self.splices.drain(mark.splices..).rev() {
            let end = splice.at + splice.len;
            self.buf.splice(splice.at..end, splice.old);
        }
        self.pos = mark.pos;
        self.line = mark.line;
        self.aliases.clone_from(&mark.aliases);
        self.next_alias = mark.next_alias;
        self.strings.truncate(mark.strings);
        self.listed = mark.listed;
        self.keep(mark);
    }

    /// This position, which is another one after a change of the text.
    pub fn spot(&self) -> (usize, usize) {
        (self.pos, self.changes)
    }

    /// Where this is in the source, which an alias has no place in.
    pub fn place(&self) -> Option<usize> {
        let aliased = self.aliases.iter().any(|alias| alias.end > self.pos);
        (!aliased).then(|| self.taken - (self.buf.len() - self.pos))
    }

    /// How much of the text that was read is after this position. That is the
    /// same for a place when it is read again.
    pub fn left(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// End the text where so much of it is left, or not, and give what was so
    /// before.
    pub fn hold(&mut self, left: Option<usize>) -> Option<usize> {
        std::mem::replace(&mut self.held, left)
    }

    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// The text that can be read now.
    fn open(&self) -> &[u8] {
        &self.buf[..self.buf.len() - self.held.unwrap_or(0)]
    }

    /// Whether no warning came here before.
    pub fn is_new_warning(&mut self) -> bool {
        let place = self.taken - self.left();
        let new = place > self.warned;
        self.warned = self.warned.max(place);
        new
    }

    /// Whether the text read so far is the last.
    pub fn ended(&self) -> bool {
        self.pos == self.buf.len()
            && match &self.source {
                Source::Text { data, next } => *next == data.len(),
                Source::Fragment(_) | Source::Stdin | Source::Script => self.eof,
            }
    }

    /// Whether the next command starts with a line of its own, and not in the
    /// rest of an alias.
    pub fn at_line(&self) -> bool {
        self.pos == self.buf.len()
    }

    /// Whether the command that was read ends inside a saved one.
    pub fn is_split(&self) -> bool {
        let saved = self.again || self.whole;
        saved && self.at_line() && !self.ahead.is_empty()
    }

    /// Drop the rest of the current line after an error, and the lines that
    /// came with it.
    pub fn discard_line(&mut self) {
        self.pos = self.buf.len();
        self.entry.extend(self.ahead.drain(..).flatten());
    }

    /// Whether the current line has not been read to its end.
    pub fn newline_waits(&self) -> bool {
        self.buf[self.pos..].contains(&b'\n')
    }

    /// Read on after the end that a command or a here-document took. At a terminal, only
    /// that key ended.
    pub fn reopen(&mut self) {
        if self.is_stdin() {
            self.eof = false;
        }
    }

    /// Go on after a signal interrupted a command that was being read.
    pub fn resume(&mut self) {
        self.failed = None;
        self.eof = false;
        self.discard_line();
    }

    /// The next line of the source.
    fn next_line(&mut self, host: &mut dyn Host) -> io::Result<Option<Bytes>> {
        if let Some(line) = self.ahead.pop_front() {
            return Ok(Some(line));
        }
        let starts = self.entry.is_empty();
        let lines = match &mut self.source {
            Source::Text { data, next } => {
                let rest = &data[*next..];
                let stands = |command: &&Bytes| {
                    let after = rest.strip_prefix(&command[..]);
                    after.is_some_and(|after| after.is_empty() || after[0] == b'\n')
                };
                let saved = self.saved.iter().filter(stands).map(Vec::len).max();
                self.whole = starts && saved.is_some();
                let newline = saved.or_else(|| rest.iter().position(|&b| b == b'\n'));
                let len = newline.map_or(rest.len(), |i| rest.len().min(i + 1));
                *next += len;
                (len > 0).then(|| rest[..len].to_vec())
            }
            Source::Stdin => {
                // A line with only a backslash goes on all the same.
                let goes_on = !starts && self.entry.iter().all(|b| b" \t\\\n".contains(b));
                let goes_on = goes_on && self.entry.ends_with(b"\\\n");
                let lines = host.read_line(self.buf.is_empty() && !goes_on, starts)?;
                self.whole = starts && lines.as_ref().is_some_and(|lines| host.is_saved(lines));
                lines
            }
            Source::Script => host.read_script(starts)?,
            Source::Fragment(_) => None,
        };
        let mut line = lines.map(|mut lines| {
            let len = find_byte(&lines, b'\n').map_or(lines.len(), |end| end + 1);
            // Nearly always that is all of them.
            if len == lines.len() {
                return lines;
            }
            let rest = lines[len..].split_inclusive(|&b| b == b'\n');
            self.ahead.extend(rest.map(<[u8]>::to_vec));
            lines.truncate(len);
            lines
        });
        if self.again {
            line.iter().for_each(|line| host.repeat_line(starts, line));
            return Ok(line);
        }
        let (Some(text), true, Source::Text { .. }) = (&mut line, self.runs, &self.source) else {
            return Ok(line);
        };
        match host.text_line(starts, std::mem::take(text)) {
            Some(line) => Ok(Some(line)),
            None => self.next_line(host),
        }
    }

    fn refill(&mut self, host: &mut dyn Host) -> bool {
        // A here-document does not go on after its saved command.
        if self.eof || self.again && self.whole && self.ahead.is_empty() {
            return false;
        }
        if let Source::Fragment(data) = &mut self.source {
            self.eof = true;
            self.buf = data.take().unwrap_or_default();
            self.taken = self.buf.len();
            return !self.buf.is_empty();
        }
        let start = self.buf.len();
        let script = matches!(self.source, Source::Script);
        let added = (script && self.ahead.is_empty())
            .then(|| host.add_script(&mut self.buf))
            .flatten();
        let added = added.unwrap_or_else(|| {
            let line = self.next_line(host)?;
            self.buf.extend_from_slice(line.as_deref().unwrap_or_default());
            Ok(line.is_some())
        });
        match added {
            Ok(true) => {}
            ended => {
                self.failed = ended.err();
                self.eof = true;
                return false;
            }
        }
        // The last line gets a newline, unless that would continue it.
        if !self.buf.ends_with(b"\n") || self.buf.len() == start {
            let line = &self.buf[start..];
            let slashes = line.iter().rev().take_while(|&&b| b == b'\\').count();
            if self.lone_ends && slashes % 2 == 1 {
                self.buf.pop();
                self.cut = true;
            } else if !self.exact && slashes == 0 {
                self.buf.push(b'\n');
            }
        }
        // Dash shows the lines of files, and not those of a text it has.
        let kept = self.exact && self.is_text();
        if !self.seen && !kept {
            host.line_read(&self.buf[start..]);
        }
        if self.buf[start..].contains(&0) {
            self.buf.retain(|&b| b != 0);
        }
        if !script {
            self.entry.extend_from_slice(&self.buf[start..]);
        } else if self.entry.is_empty() {
            // The history has the lines of a script already, so this only says that there are some.
            self.entry.push(b'\n');
        }
        self.taken += self.buf.len() - start;
        true
    }

    /// The byte `n` past the current one, taken as it is.
    pub fn raw(&mut self, host: &mut dyn Host, n: usize) -> Option<u8> {
        if self.held.is_some() {
            return self.open().get(self.pos + n).copied();
        }
        while self.buf.len() <= self.pos + n {
            if !self.refill(host) {
                return None;
            }
        }
        Some(self.buf[self.pos + n])
    }

    /// The byte `n` past the current one, with line continuations removed.
    /// No byte before it may be a backslash.
    #[inline]
    pub fn at(&mut self, host: &mut dyn Host, n: usize) -> Option<u8> {
        let text = self.buf.get(self.pos..).unwrap_or_default();
        match (n, text) {
            (0, &[b, ..]) | (1, &[b, _, ..]) if b == b'\\' || self.held.is_some() => {
                self.further(host, n)
            }
            (0, &[b, ..]) => Some(b),
            (1, &[_, b, ..]) if b != b'\\' => Some(b),
            _ => self.further(host, n),
        }
    }

    #[inline(never)]
    fn further(&mut self, host: &mut dyn Host, n: usize) -> Option<u8> {
        // At the end of a line comes the next one.
        let ends = self.pos == self.buf.len() && self.held.is_none();
        if ends && !self.refill(host) {
            return None;
        }
        if n == 0 {
            if let Some(b) = self.byte_at(0).filter(|&b| b != b'\\') {
                return Some(b);
            }
        }
        // Nearly always the text is there and has no continuation.
        if let Some(&[ref before @ .., last]) = self.open().get(self.pos..=self.pos + n) {
            if last != b'\\' && !before.contains(&b'\\') {
                return Some(last);
            }
        }
        for i in 0..=n {
            while self.raw(host, i) == Some(b'\\') && self.raw(host, i + 1) == Some(b'\n') {
                let at = self.pos + i;
                self.splice(at, at + 2, &[]);
                self.line += 1;
            }
        }
        self.raw(host, n)
    }

    /// The current byte, if it was read already.
    pub fn peek(&self) -> Option<u8> {
        self.buf.get(self.pos).copied()
    }

    /// How many bytes of the text that was read are plain, from `n` past the
    /// current one on.
    pub fn run(&self, n: usize, plain: impl Fn(u8) -> bool) -> usize {
        let rest = self.open().get(self.pos + n..).unwrap_or_default();
        rest.iter().take_while(|&&b| plain(b)).count()
    }

    /// The byte `n` past the current one, if it was read already.
    pub fn byte_at(&self, n: usize) -> Option<u8> {
        self.open().get(self.pos + n).copied()
    }

    #[inline]
    pub fn advance(&mut self, count: usize) {
        let end = self.pos + count;
        if count == 1 && self.aliases.is_empty() {
            self.line += usize::from(self.buf[self.pos] == b'\n');
            self.pos = end;
            return;
        }
        if self.aliases.is_empty() {
            let passed = &self.buf[self.pos..end];
            self.line += passed.iter().filter(|&&b| b == b'\n').count();
            self.pos = end;
            return;
        }
        self.advance_aliased(end);
    }

    /// Go on to `end`. A newline in an alias is not one of the script's.
    fn advance_aliased(&mut self, end: usize) {
        let own = self.aliases.iter().map(|alias| alias.end).max();
        let start = own.unwrap_or(0).clamp(self.pos, end);
        let passed = &self.buf[start..end];
        self.line += passed.iter().filter(|&&b| b == b'\n').count();
        self.pos = end;
    }

    /// Go over text that has no newline.
    #[inline]
    pub fn pass(&mut self, count: usize) {
        self.pos += count;
    }

    /// Go to the end of the current line, or of the text if it has no other end.
    pub fn pass_line(&mut self, host: &mut dyn Host) {
        while self.raw(host, 0).is_some() {
            let rest = &self.open()[self.pos..];
            if let Some(len) = find_byte(rest, b'\n') {
                self.pos += len;
                return;
            }
            self.pos += rest.len();
        }
    }

    /// Take the rest of the current line, with its newline.
    pub fn take_line(&mut self, host: &mut dyn Host) -> Option<Bytes> {
        self.raw(host, 0)?;
        let rest = &self.open()[self.pos..];
        let len = find_byte(rest, b'\n').map_or(rest.len(), |i| i + 1);
        let line = rest[..len].to_vec();
        self.advance(len);
        Some(line)
    }

    /// Text that was read already, from `n` past the current byte on.
    pub fn text_at(&self, n: usize, len: usize) -> &[u8] {
        &self.buf[self.pos + n..][..len]
    }

    pub fn slice(&self, start: usize) -> &[u8] {
        &self.buf[start..self.pos]
    }
    pub fn between(&self, start: usize, end: usize) -> &[u8] {
        &self.buf[start..end]
    }

    /// The line that holds an offset, for a syntax error.
    pub fn line_around(&self, pos: usize) -> &[u8] {
        let start = self.buf[..pos]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        let rest = &self.buf[start..];
        &rest[..rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len())]
    }

    /// The text that ends at a position, or before it if that is a blank, back
    /// to a blank or an operator, as messages about `[[` quote it.
    pub fn text_before(&self, pos: usize) -> &[u8] {
        let line = self.line_around(pos.min(self.buf.len()));
        let start = line.as_ptr() as usize - self.buf.as_ptr() as usize;
        let blank = |b: u8| matches!(b, b' ' | b'\t');
        let Some(last) = (0..line.len().min(pos + 1 - start)).rfind(|&i| !blank(line[i])) else {
            return b"";
        };
        let stops = |b: u8| blank(b) || matches!(b, b';' | b'|' | b'&');
        let first = match line[..=last].iter().rposition(|&b| stops(b)) {
            Some(i) if i < last && blank(line[i]) => i + 1,
            Some(i) => i,
            None => 0,
        };
        &line[first..=last]
    }

    fn splice(&mut self, start: usize, end: usize, text: &[u8]) {
        self.changes += 1;
        let old = self.buf.splice(start..end, text.iter().copied());
        if self.marks > 0 {
            self.splices.push(Splice {
                at: start,
                len: text.len(),
                old: old.collect(),
            });
        } else {
            drop(old);
        }
        let moved = |mark: usize| {
            if mark >= end {
                mark - (end - start) + text.len()
            } else {
                mark
            }
        };
        for alias in &mut self.aliases {
            alias.end = moved(alias.end);
        }
        self.next_alias = self.next_alias.map(moved);
    }

    /// Replace a name at the current position with its alias.
    pub fn expand_alias(&mut self, host: &mut dyn Host, len: usize) -> bool {
        let name = self.buf[self.pos..self.pos + len].to_vec();
        let pos = self.pos;
        if self.aliases.iter().any(|a| a.end > pos && a.name == name) {
            return false;
        }
        let Some(value) = host.alias(&name) else {
            return false;
        };
        self.splice(pos, pos + len, &value);
        let end = pos + value.len();
        self.aliases.push(Active { name, end });
        if matches!(value.last(), Some(b' ' | b'\t')) {
            self.next_alias = Some(end);
        }
        true
    }

    /// Whether this word follows an alias value that ends in a blank.
    pub fn after_alias(&mut self) -> bool {
        let pos = self.pos;
        self.after_alias_at(pos)
    }

    /// The same for a word that began at a position.
    pub fn after_alias_at(&mut self, start: usize) -> bool {
        self.next_alias.take_if(|end| start >= *end).is_some()
    }
}
