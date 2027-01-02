//! Vim's substitutions: what a replacement stands for, and which matches a command changes
//! (its reference manual, change.txt, sub-replace-special and s_flags).
use super::{
    buffer::{properties::Step, Buffer, Text},
    commands::Waiting,
    pattern::{Alone, Found, Pattern, Place, Source},
    substitute::Substitution,
    Editor, Lock, Result,
};
use bu_bytes::{ByteSlice, ByteString, Unit};
use std::{io::Write, rc::Rc};

/// A part of a replacement.
#[derive(Clone, Copy, Debug)]
enum Piece {
    Unit(Unit),
    Group(usize),
    /// The case of what follows: upper, lower, or as it is.
    Case(Option<bool>),
    /// The case of the next character.
    Once(bool),
    /// The end of a line, and the character that asked for it.
    Break(char),
}

/// Bring a replacement to the form of the option magic, with the one before it for ~.
pub(super) fn resolve(raw: &[u8], magic: bool, before: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((&b, tail)) = rest.split_first() {
        let quoted = b == b'\\' && !tail.is_empty();
        let c = if quoted { tail[0] } else { b };
        rest = if quoted { &tail[1..] } else { tail };
        match c {
            b'~' if quoted != magic => {
                out.extend_from_slice(before.ok_or("No previous substitution")?);
            }
            b'&' if quoted != magic => out.push(c),
            b'&' | b'~' => out.extend([b'\\', c]),
            _ if quoted => out.extend([b'\\', c]),
            _ => out.push(c),
        }
    }
    Ok(out)
}

fn pieces(replacement: &[u8]) -> Vec<Piece> {
    let mut units = replacement.units();
    let mut pieces = Vec::new();
    while let Some(unit) = units.next() {
        let Unit::Scalar(c) = unit else {
            pieces.push(Piece::Unit(unit));
            continue;
        };
        pieces.push(match c {
            '&' => Piece::Group(0),
            '\r' | '\n' => Piece::Break(c),
            '\\' => match units.next().unwrap_or(unit) {
                Unit::Scalar(n @ '0'..='9') => Piece::Group(n as usize - '0' as usize),
                Unit::Scalar('r') => Piece::Break('\r'),
                Unit::Scalar('n') => Piece::Unit(Unit::Scalar('\0')),
                Unit::Scalar('t') => Piece::Unit(Unit::Scalar('\t')),
                Unit::Scalar('b') => Piece::Unit(Unit::Scalar('\x08')),
                Unit::Scalar(c @ ('u' | 'l')) => Piece::Once(c == 'u'),
                Unit::Scalar(c @ ('U' | 'L')) => Piece::Case(Some(c == 'U')),
                Unit::Scalar('e' | 'E') => Piece::Case(None),
                other => Piece::Unit(other),
            },
            _ => Piece::Unit(unit),
        });
    }
    pieces
}

/// Add the text between two places, with a newline between its lines.
fn copy(source: &dyn Source, from: Place, to: Place, out: &mut Vec<u8>) {
    let line = |row| source.line(row).unwrap_or_default();
    if from.row == to.row {
        out.extend_from_slice(&line(from.row)[from.col..to.col]);
        return;
    }
    out.extend_from_slice(&line(from.row)[from.col..]);
    for row in from.row + 1..to.row {
        out.push(b'\n');
        out.extend_from_slice(line(row));
    }
    out.push(b'\n');
    out.extend_from_slice(&line(to.row)[..to.col]);
}

/// Add what a match becomes.
fn expand(pieces: &[Piece], source: &dyn Source, found: &Found, out: &mut ByteString) {
    let (mut case, mut once) = (None, None);
    let mut text = Vec::new();
    for piece in pieces {
        text.clear();
        match *piece {
            Piece::Case(to) => case = to,
            Piece::Once(to) => once = Some(to),
            Piece::Break(_) => out.push(b'\n'),
            Piece::Unit(unit) if case.or(once).is_none() => out.push_unit(unit),
            Piece::Unit(unit) => {
                let mut one = ByteString::default();
                one.push_unit(unit);
                text.extend_from_slice(&one);
            }
            Piece::Group(n) => {
                if let Some((from, to)) = found.groups[n] {
                    let plain = case.or(once).is_none();
                    copy(source, from, to, if plain { &mut out.0 } else { &mut text });
                }
            }
        }
        if case.or(once).is_none() {
            out.extend_from_slice(&text);
            continue;
        }
        for unit in text.units() {
            match (unit, once.take().or(case)) {
                (Unit::Scalar(c), Some(true)) => {
                    c.to_uppercase()
                        .for_each(|c| out.push_unit(Unit::Scalar(c)));
                }
                (Unit::Scalar(c), Some(false)) => {
                    c.to_lowercase()
                        .for_each(|c| out.push_unit(Unit::Scalar(c)));
                }
                _ => out.push_unit(unit),
            }
        }
    }
}

/// The place after the character at a place, or nothing at the end of the line.
fn after(source: &dyn Source, at: Place) -> Option<Place> {
    let line = source.line(at.row)?;
    let col = at.col + line.get(at.col..)?.units().next()?.width();
    Some(Place { col, ..at })
}

/// The matches of a substitution, one after the other. Without the flag g there is one in
/// each line. After a match that goes on to a later line, the rest of that line comes next.
struct Matches {
    global: bool,
    /// Where to look next. `last` is the last line of the range.
    here: Option<Place>,
    last: usize,
    /// Where the match before ended. An empty one there does not count.
    ended: Option<Place>,
}

impl Matches {
    fn new(global: bool, row: usize, last: usize) -> Self {
        Self {
            global,
            here: Some(Place { row, col: 0 }),
            last,
            ended: None,
        }
    }

    /// The next match in the line where the search is.
    fn next(&mut self, pattern: &Pattern, source: &dyn Source) -> Result<Option<Found>> {
        while let Some(here) = self.here {
            let Some(found) = pattern.find_from(source, here.row, here.col)? else {
                self.here = None;
                break;
            };
            let (from, to) = (found.from(), found.to());
            if from.row > here.row && source.line(from.row).is_none() {
                // It starts after the last line, where there is no text.
                self.here = None;
                break;
            }
            let again = from == to && self.ended == Some(from);
            // The end of the line is only searched for more if a match can go beyond it.
            let width = source.line(here.row).map_or(0, <[u8]>::len);
            let more = |at: &Place| at.col < width || pattern.takes_lines();
            self.here = if to.row > here.row {
                (to.row <= self.last).then_some(to)
            } else if !self.global && !again {
                None
            } else if from == to {
                after(source, to).filter(more)
            } else {
                Some(to).filter(more)
            };
            if !again {
                self.ended = Some(to);
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
}

/// Do something for the first match in a text that is no line of a file, or for all of them.
/// Measured: other than for :s, an empty one counts right after another one and at the end, but
/// not after one that went up to the end.
pub(super) fn each_match(
    pattern: &Pattern,
    text: &[u8],
    all: bool,
    mut run: impl FnMut(&Found) -> Result<()>,
) -> Result<()> {
    let mut from = 0;
    while let Some(found) = pattern.find_text(text, from)? {
        super::value::still_wanted()?;
        run(&found)?;
        let (first, last) = (found.from().col, found.to().col);
        let next = text[last..].units().next().map_or(0, Unit::width);
        if !all || next == 0 {
            break;
        }
        from = if first == last { last + next } else { last };
    }
    Ok(())
}

impl Substitution {
    pub(super) fn made(&self) -> Made {
        Made(pieces(&self.replacement))
    }
}

/// A replacement in its parts.
pub(super) struct Made(Vec<Piece>);

/// What a substitution makes of some lines.
pub(super) struct Replaced {
    /// The last line that a match reached.
    pub to: usize,
    /// The new text, with newlines between its lines.
    pub text: Vec<u8>,
    pub count: usize,
    /// What took the place of what, if a line has properties.
    pub steps: Vec<Step>,
}

impl Made {
    /// The replacement of :s after a name, or of substitute(). Measured: ~ stands for itself,
    /// and \r, \n, and a newline are the characters.
    pub(super) fn for_text(replacement: &[u8]) -> Self {
        let mut pieces = pieces(replacement);
        for piece in &mut pieces {
            match *piece {
                Piece::Break(c) => *piece = Piece::Unit(Unit::Scalar(c)),
                Piece::Unit(Unit::Scalar('\0')) => *piece = Piece::Unit(Unit::Scalar('\n')),
                _ => {}
            }
        }
        Self(pieces)
    }

    /// Change the first match in a text that is no line of a file, or all of them.
    pub(super) fn replace_in(&self, pattern: &Pattern, text: &[u8], all: bool) -> Result<Vec<u8>> {
        let source = Alone(text, 1);
        let mut out = ByteString(Vec::with_capacity(text.len()));
        let mut copied = 0;
        each_match(pattern, text, all, |found| {
            out.extend_from_slice(&text[copied..found.from().col]);
            expand(&self.0, &source, found, &mut out);
            copied = found.to().col;
            super::value::fits(out.0.len())
        })?;
        out.extend_from_slice(&text[copied..]);
        Ok(out.0)
    }

    /// Change the matches that start in a line, and in the lines that they go on to.
    pub(super) fn replace(
        &self,
        pattern: &Pattern,
        buffer: &Buffer,
        global: bool,
        (row, last): (usize, usize),
        mut accept: impl FnMut(&[u8], &[u8], usize) -> bool,
    ) -> Result<Option<Replaced>> {
        let mut matches = Matches::new(global, row, last);
        let mut out = ByteString::default();
        let mut copied = Place { row, col: 0 };
        let mut count = 0;
        let mut steps = Vec::new();
        // Where a line starts in the text of all of them, with newlines between them.
        let mut start = (row, 0);
        while let Some(found) = matches.next(pattern, buffer)? {
            let (from, to) = (found.from(), found.to());
            let line = buffer.line(from.row).unwrap_or_default();
            copy(buffer, copied, from, &mut out);
            copied = from;
            let end = if to.row > from.row {
                line.len()
            } else {
                to.col
            };
            if accept(
                &out,
                line.get(from.col..).unwrap_or_default(),
                end - from.col,
            ) {
                let before = out.len();
                expand(&self.0, buffer, &found, &mut out);
                if buffer.has_properties() {
                    let mut offset = |place: Place| {
                        while start.0 < place.row {
                            start.1 += buffer.line(start.0).map_or(0, <[u8]>::len) + 1;
                            start.0 += 1;
                        }
                        start.1 + place.col
                    };
                    let at = offset(from);
                    steps.push(Step {
                        at,
                        gone: offset(to) - at,
                        come: out.len() - before,
                        keeps: true,
                    });
                }
                copied = to;
                count += 1;
            }
        }
        if count == 0 {
            return Ok(None);
        }
        let rest = buffer.line(copied.row).unwrap_or_default();
        out.extend_from_slice(&rest[copied.col..]);
        Ok(Some(Replaced {
            to: copied.row.min(buffer.rows()),
            text: out.0,
            count,
            steps,
        }))
    }
}

/// A substitution that asks before each change, for a screen editor.
pub(super) struct Asking {
    pattern: Rc<Pattern>,
    made: Made,
    replacement: Vec<u8>,
    global: bool,
    /// Its last line is that of the lines that were there before the first replacement. No
    /// answer adds one to these.
    matches: Matches,
    row: usize,
    /// The line of the search as it was, and how far its rest has moved since.
    line: Text,
    moved: isize,
    /// Whether this line has changed.
    pub(crate) counted: bool,
    found: Option<Found>,
    /// The file and the state of its text when it asked.
    asked: (usize, u64),
}

/// The text with the line of the search as it was, because what a change puts in is not
/// searched.
struct Before<'a> {
    buffer: &'a Buffer,
    row: usize,
    line: &'a [u8],
}

impl Source for Before<'_> {
    fn line(&self, row: usize) -> Option<&[u8]> {
        if row == self.row {
            Some(self.line)
        } else {
            Buffer::line(self.buffer, row)
        }
    }
}

impl Asking {
    pub(super) fn new(
        pattern: Rc<Pattern>,
        sub: &Substitution,
        global: bool,
        buffer: &Buffer,
        (first, last): (usize, usize),
    ) -> Self {
        Self {
            pattern,
            made: sub.made(),
            replacement: sub.replacement.clone(),
            global,
            matches: Matches::new(global, first, last),
            row: first,
            line: buffer.line(first).unwrap_or_default().into(),
            moved: 0,
            counted: false,
            found: None,
            asked: (0, 0),
        }
    }

    fn start(&mut self, buffer: &Buffer, row: usize, last: usize) {
        self.matches = Matches::new(self.global, row, last);
        self.row = row;
        self.line = buffer.line(row).unwrap_or_default().into();
        self.moved = 0;
        self.counted = false;
    }

    /// Go to the next match. Returns whether there is one.
    fn seek(&mut self, buffer: &Buffer) -> Result<bool> {
        loop {
            let source = Before {
                buffer,
                row: self.row,
                line: &self.line,
            };
            self.found = self.matches.next(&self.pattern, &source)?;
            if self.found.is_some() {
                return Ok(true);
            }
            if self.row >= self.matches.last {
                return Ok(false);
            }
            self.start(buffer, self.row + 1, self.matches.last);
        }
    }

    /// Where a place of the search is in the text now.
    fn now(&self, at: Place) -> usize {
        if at.row == self.row {
            at.col.saturating_add_signed(self.moved)
        } else {
            at.col
        }
    }

    /// Change the match or pass over it. Returns the line that changed.
    fn answer(&mut self, buffer: &mut Buffer, yes: bool) -> Option<usize> {
        let found = self.found.take()?;
        let (from, to) = (found.from(), found.to());
        let (start, end) = (self.now(from), self.now(to));
        let (mut row, mut col) = (to.row, end);
        let after_line: Option<Text> =
            (to.row > self.row).then(|| buffer.line(to.row).unwrap_or_default().into());
        // The lines that are still to be searched. A replacement moves them, and adds none.
        let left = self.matches.last.saturating_sub(to.row);
        if yes {
            let source = Before {
                buffer,
                row: self.row,
                line: &self.line,
            };
            let mut text = ByteString::default();
            text.extend_from_slice(&buffer.line(from.row).unwrap_or_default()[..start]);
            expand(&self.made.0, &source, &found, &mut text);
            let tail = buffer.line(to.row).unwrap_or_default()[end..].to_vec();
            let mut lines: Vec<Vec<u8>> = text.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
            let removed = to.row.min(buffer.rows()) + 1 - from.row;
            row = from.row + lines.len() - 1;
            let end = lines.last_mut()?;
            col = end.len();
            end.extend(tail);
            let lines = lines.into_iter().map(Text::from).collect();
            // The lines are there, because the match is.
            let _ = buffer.edit(from.row - 1, removed, lines);
        }
        let beyond = to.row > self.matches.last;
        self.matches.last = row + left;
        let mut next = Some(Place { row, col: to.col });
        self.matches.ended = next;
        if let Some(line) = after_line {
            self.line = line;
            self.counted = false;
            if beyond {
                (self.matches.last, next) = (row, None);
            }
        } else if !self.global {
            next = None;
        } else if from == to {
            next = after(
                &Before {
                    buffer,
                    row,
                    line: &self.line,
                },
                Place { row, col: to.col },
            );
        }
        self.row = row;
        self.moved = col as isize - to.col as isize;
        self.matches.here = next;
        yes.then_some(row)
    }
}

impl Editor {
    /// The new text of some lines where an expression says what each match becomes: Vim's
    /// reference manual, sub-replace-expression. Also returns how many matches there were.
    pub(super) fn made_lines(
        &mut self,
        pattern: &Pattern,
        sub: &Substitution,
        global: bool,
        (lo, hi): (usize, usize),
        out: &mut dyn Write,
    ) -> Result<(usize, Vec<(usize, usize, Vec<u8>)>)> {
        let with = super::value::Value::Text(sub.replacement.clone());
        let place = (self.buffer.dot, self.cursor);
        let (mut changes, mut row, mut all) = (Vec::new(), lo, 0);
        while row <= hi {
            self.checkpoint()?;
            let mut matches = Matches::new(global, row, hi);
            let (mut new, mut copied, mut count) = (Vec::new(), Place { row, col: 0 }, 0);
            while let Some(found) = matches.next(pattern, &self.buffer)? {
                let (from, to) = (found.from(), found.to());
                copy(&self.buffer, copied, from, &mut new);
                let group = |span: &Option<(Place, Place)>| {
                    let mut text = Vec::new();
                    if let Some((from, to)) = *span {
                        copy(&self.buffer, from, to, &mut text);
                    }
                    text
                };
                let groups = found.groups.iter().map(group).collect();
                let version = self.buffer.revision();
                (self.buffer.dot, self.cursor) = (from.row, from.col);
                let made = self.locked(Lock::Text, |editor| editor.made_by(&with, groups, out));
                (self.buffer.dot, self.cursor) = place;
                self.unchanged(version)?;
                // A carriage return ends a line too.
                new.extend(
                    made?
                        .into_iter()
                        .map(|b| if b == b'\r' { b'\n' } else { b }),
                );
                (copied, count) = (to, count + 1);
            }
            let mut last = row;
            if count > 0 {
                let rest = self.buffer.line(copied.row).unwrap_or_default();
                new.extend_from_slice(&rest[copied.col..]);
                last = copied.row.min(self.buffer.rows());
                changes.push((row, last, new));
            }
            all += count;
            row = last + 1;
        }
        Ok((all, changes))
    }
    /// Where the match is that a substitution asks about, and what would take its place.
    pub fn question(&self) -> Option<((usize, usize), (usize, usize), &[u8])> {
        let asking = self.asking.as_ref()?;
        let found = asking.found.as_ref()?;
        let (from, to) = (found.from(), found.to());
        let end = if to.row > from.row {
            self.buffer.line(from.row).map_or(0, <[u8]>::len)
        } else {
            asking.now(to)
        };
        // A timer or an event can have left less text while nobody answered.
        let row = from.row.clamp(1, self.buffer.len().max(1));
        let line = self.buffer.line(row).unwrap_or_default();
        let place = |mut col: usize| {
            col = col.min(line.len());
            while !line.is_boundary(col) {
                col -= 1;
            }
            col
        };
        let (from, end) = (place(asking.now(from)), place(end));
        Some(((row, from), (row, end.max(from)), &asking.replacement))
    }
    /// Whether the text is another one than when it was asked about.
    fn is_past_asking(&self) -> bool {
        let now = (self.number, self.buffer.revision());
        self.asking
            .as_ref()
            .is_some_and(|asking| asking.asked != now)
    }

    /// Go to the next match to ask about, or end. Returns whether there is one.
    pub(super) fn ask_next(&mut self) -> Result<bool> {
        let Some(asking) = &mut self.asking else {
            return Ok(false);
        };
        let found = asking.seek(&self.buffer);
        match found {
            Ok(true) => asking.asked = (self.number, self.buffer.revision()),
            Ok(false) => self.end_asking(),
            Err(_) => self.abandon(),
        }
        found
    }

    /// End a substitution that asks. It says how much it substituted, unless it is one of :g,
    /// which says it at its end.
    fn end_asking(&mut self) {
        self.asking = None;
        if !self.in_global && !self.later.iter().any(Waiting::is_global) {
            self.tell_substitutions();
        }
    }

    /// Give up a substitution that asks, with all that waits for its answers.
    fn abandon(&mut self) {
        self.asking = None;
        self.later.clear();
        self.tell_substitutions();
    }

    /// Answer the question with a key, as Vim has them: y, n, a for all, q, or l for the
    /// last one. Ctrl-C ends the whole command line. Returns where the cursor goes at the
    /// end, and nothing until then.
    pub fn reply(&mut self, key: u8) -> Result<Option<(usize, usize)>> {
        let result = self.answer(key);
        self.settle_text();
        result
    }
    fn answer(&mut self, key: u8) -> Result<Option<(usize, usize)>> {
        let Some((from, ..)) = self.question() else {
            return Ok(Some((self.buffer.current(), 0)));
        };
        let mut place = from;
        self.buffer.focus(from.0);
        let yes = matches!(key, b'y' | b'a' | b'l');
        if key == 3 {
            self.abandon();
            return Err("Interrupted");
        }
        if self.is_past_asking() {
            // What it asked about can be gone, or be other text.
            self.end_asking();
            self.note = "The text changed before the answer".into();
            return Ok(Some(place));
        }
        if !yes && key != b'n' {
            self.end_asking();
            return Ok(Some(place));
        }
        loop {
            if crate::interrupted() {
                return self.answer(3);
            }
            if let Some(asking) = &mut self.asking {
                let counted = asking.counted;
                if let Some(row) = asking.answer(&mut self.buffer, yes) {
                    asking.counted = true;
                    self.substituted.0 += 1;
                    self.substituted.1 += usize::from(!counted);
                    place = (row, 0);
                }
            }
            if key == b'l' {
                self.end_asking();
                return Ok(Some(place));
            }
            if !self.ask_next()? {
                if key == b'a' {
                    let line = self.buffer.line(place.0).unwrap_or_default();
                    let text = line.iter().position(|b| !matches!(b, b' ' | b'\t'));
                    place.1 = text.unwrap_or(line.len().saturating_sub(1));
                }
                return Ok(Some(place));
            }
            if key != b'a' {
                self.finish_line();
                let now = (self.number, self.buffer.revision());
                if let Some(asking) = &mut self.asking {
                    asking.asked = now;
                }
                return Ok(None);
            }
        }
    }

    /// Say how much was substituted, unless it is little.
    pub(super) fn tell_substitutions(&mut self) {
        let (count, lines) = std::mem::take(&mut self.substituted);
        if count > self.num("report") {
            let plural = |n: usize| if n == 1 { "" } else { "s" };
            let (a, b) = (plural(count), plural(lines));
            self.note = format!("{count} substitution{a} on {lines} line{b}");
        }
    }
}
