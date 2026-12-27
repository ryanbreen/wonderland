//! History expansion, which history(3) describes, and the words of a line.
use crate::history::History;

/// The characters that end a word without quotes, besides blanks.
const DELIMITERS: &[u8] = b"();&|<>";

fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n')
}

/// The place after a quoted part of a line, or after one plain character.
pub fn after_quoted(line: &[u8], at: usize) -> usize {
    let end = line.len();
    match line[at] {
        b'\\' => (at + 2).min(end),
        quote @ (b'\'' | b'"' | b'`') => {
            let mut i = at + 1;
            while i < end && line[i] != quote {
                i += if line[i] == b'\\' && quote != b'\'' {
                    2
                } else {
                    1
                };
            }
            (i + 1).min(end)
        }
        b'$' if line.get(at + 1) == Some(&b'(') => {
            let mut depth = 0;
            let mut i = at + 1;
            while i < end {
                match line[i] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    b'\\' | b'\'' | b'"' => {
                        i = after_quoted(line, i);
                        continue;
                    }
                    _ => {}
                }
                i += 1;
                if depth == 0 {
                    break;
                }
            }
            i
        }
        b'$' if line.get(at + 1) == Some(&b'\'') => after_quoted(line, at + 1),
        _ => at + 1,
    }
}

/// The place after `${...}`, which can have others in it.
pub fn after_braces(line: &[u8], start: usize) -> usize {
    let mut at = start + 2;
    while let Some(&b) = line.get(at) {
        at = match b {
            b'}' => return at + 1,
            b'$' if line.get(at + 1) == Some(&b'{') => after_braces(line, at),
            _ => after_quoted(line, at),
        };
    }
    line.len()
}

/// The end of the word that starts at a place.
fn word_end(line: &[u8], start: usize) -> usize {
    let at = |i: usize| line.get(i).copied().unwrap_or(0);
    if DELIMITERS.contains(&at(start)) {
        let two = at(start) == at(start + 1) && at(start) != b'(' && at(start) != b')';
        let joined = matches!(
            (at(start), at(start + 1)),
            (b'<' | b'>', b'&') | (b'&' | b'<', b'>') | (b'>', b'|') | (b'|', b'&')
        );
        let paren = matches!(at(start), b'<' | b'>') && at(start + 1) == b'(';
        if !paren {
            let third = two && at(start) == b'<' && matches!(at(start + 2), b'<' | b'-');
            return start + 1 + usize::from(two || joined) + usize::from(third);
        }
    }
    let mut i = start;
    // A substitution of a process is one word.
    if matches!(at(i), b'<' | b'>') && at(i + 1) == b'(' {
        let end = line[i..].iter().position(|&b| b == b')');
        i = end.map_or(line.len(), |end| i + end + 1);
    }
    while i < line.len() && !is_blank(line[i]) && !DELIMITERS.contains(&line[i]) {
        i = after_quoted(line, i);
    }
    i
}

/// The words of a line, as the shell would read them, up to a comment.
pub fn words(line: &[u8], comment: u8) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut i = 0;
    while i < line.len() {
        if is_blank(line[i]) {
            i += 1;
            continue;
        }
        if line[i] == comment {
            break;
        }
        let end = word_end(line, i).max(i + 1);
        words.push(line[i..end].to_vec());
        i = end;
    }
    words
}

fn ends_word(b: u8) -> bool {
    is_blank(b) || DELIMITERS.contains(&b)
}

/// The end of the word at a place or after it.
pub fn word_after(line: &[u8], at: usize) -> usize {
    let mut i = at;
    while i < line.len() && ends_word(line[i]) {
        i += 1;
    }
    while i < line.len() && !ends_word(line[i]) {
        i = after_quoted(line, i);
    }
    i
}

/// The start of the word before a place.
pub fn word_before(line: &[u8], at: usize) -> usize {
    let (mut i, mut last) = (0, 0);
    while i < line.len() {
        while i < line.len() && ends_word(line[i]) {
            i += 1;
        }
        if i >= at {
            break;
        }
        last = i;
        i = word_after(line, i);
    }
    last
}

/// The start of the word that holds a place, for completion.
pub fn word_start(line: &[u8], at: usize, breaks: &[u8]) -> (usize, Option<u8>) {
    let mut start = 0;
    let mut quote = None;
    let mut i = 0;
    while i < at {
        let b = line[i];
        match (quote, b) {
            (Some(b'\''), b'\'') | (Some(b'"'), b'"') => quote = None,
            (Some(b'"') | None, b'\\') => i += 1,
            (Some(_), _) => {}
            (None, b'\'' | b'"') => {
                quote = Some(b);
                start = i + 1;
            }
            (None, b) if breaks.contains(&b) => start = i + 1,
            _ => {}
        }
        i += 1;
    }
    (start.min(at), quote)
}

/// Marks an open `$'...'`, where a backslash protects a quote.
const ESCAPES: u8 = b'e';

/// What an expansion remembers for the next one.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    /// The two sides of the last substitution.
    change: Option<(Vec<u8>, Vec<u8>)>,
    /// The string of the last `!?string?`, and the word that it found.
    searched: Option<Vec<u8>>,
    found: Option<Vec<u8>>,
}

/// How the shell reads the line.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// `histchars`: expansion, quick substitution, and comment.
    pub event: u8,
    pub quick: u8,
    pub comment: u8,
    /// `!(` starts a pattern.
    pub patterns: bool,
    /// Double quotes keep `!` too.
    pub strict: bool,
    /// The quote that the lines before this one left open.
    pub quote: Option<u8>,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            event: b'!',
            quick: b'^',
            comment: b'#',
            patterns: false,
            strict: false,
            quote: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Expanded {
    pub text: Vec<u8>,
    /// Whether anything was expanded.
    pub changed: bool,
    /// `:p` asks only to see it.
    pub only_shown: bool,
}

/// An expansion in a line, while it is read.
struct Reader<'a> {
    line: &'a [u8],
    at: usize,
    history: &'a History,
    /// Only the commands before this place count.
    place: usize,
    memory: &'a mut Memory,
    rules: Rules,
    only_shown: bool,
    /// Whether this is inside double quotes.
    quoted: bool,
}

type Failed = Vec<u8>;

fn failed(text: &[u8], reason: &str) -> Failed {
    [text, b": ", reason.as_bytes()].concat()
}

/// Expand the events in a line. An error is a message without the name of
/// the shell.
pub fn expand(
    line: &[u8],
    history: &History,
    place: usize,
    memory: &mut Memory,
    rules: Rules,
) -> Result<Expanded, Failed> {
    let mut out = Expanded::default();
    // `^old^new^` is `!!:s^old^new^`.
    let quick: Vec<u8>;
    let line = if line.first() == Some(&rules.quick) && rules.quick != 0 && rules.quote.is_none() {
        let event = rules.event;
        quick = [&[event, event, b':', b's'][..], line].concat();
        &quick
    } else {
        line
    };
    let mut reader = Reader {
        line,
        at: 0,
        history,
        place,
        memory,
        rules,
        only_shown: false,
        quoted: false,
    };
    // The quotes and the command substitutions that are open.
    let mut open: Vec<u8> = rules.quote.into_iter().collect();
    while reader.at < line.len() {
        let at = reader.at;
        let b = line[at];
        let next = line.get(at + 1).copied();
        let before = at.checked_sub(1).map(|i| line[i]);
        let top = open.last().copied();
        let double = top == Some(b'"');
        if b == b'\\' && top != Some(b'\'') {
            // A backslash keeps the next character, and stays.
            let end = (at + 2).min(line.len());
            out.text.extend(&line[at..end]);
            reader.at = end;
            continue;
        }
        let single = matches!(top, Some(b'\'' | ESCAPES));
        match (top, b) {
            (Some(ESCAPES), b'\'') | (Some(b'('), b')') => {
                open.pop();
            }
            (Some(top), _) if b == top && b != b'(' => {
                open.pop();
            }
            _ if single => {}
            (_, b'\'') if double => {}
            (_, b'\'') if before == Some(b'$') => open.push(ESCAPES),
            (Some(b'('), b'(') | (_, b'\'' | b'"' | b'`') => open.push(b),
            (_, b'(') if before == Some(b'$') => open.push(b),
            _ => {}
        }
        let comment = b == rules.comment && b != 0 && !single && !double;
        if comment && before.is_none_or(|b| ends_word(b)) {
            out.text.extend(&line[at..]);
            break;
        }
        let kept = single || rules.strict && double;
        let plain = match next {
            _ if b != rules.event || kept => true,
            None => true,
            Some(next) if is_blank(next) || next == b'=' => true,
            Some(b'(') if rules.patterns => true,
            Some(b'"') if double => true,
            // `$!`, `${!name}`, and `[!a]` are not events.
            _ => match before {
                Some(b'$') => true,
                Some(b'{') if at > 1 && line[at - 2] == b'$' => true,
                Some(b'[') => line[at..].contains(&b']'),
                _ => false,
            },
        };
        if plain {
            out.text.push(b);
            reader.at += 1;
            continue;
        }
        reader.quoted = double;
        let text = reader.event(&out.text)?;
        out.text.extend(text);
        out.changed = true;
    }
    out.only_shown = reader.only_shown;
    Ok(out)
}

impl Reader<'_> {
    fn peek(&self, ahead: usize) -> Option<u8> {
        self.line.get(self.at + ahead).copied()
    }

    fn number(&mut self) -> Option<usize> {
        let digits = self.line[self.at..]
            .iter()
            .take_while(|b| b.is_ascii_digit());
        let digits: Vec<_> = digits.collect();
        if digits.is_empty() {
            return None;
        }
        self.at += digits.len();
        Some(digits.iter().fold(0_usize, |n, &&digit| {
            n.saturating_mul(10).saturating_add((digit - b'0').into())
        }))
    }

    /// Read a designator from its `!`. The result is what replaces it.
    fn event(&mut self, so_far: &[u8]) -> Result<Vec<u8>, Failed> {
        let start = self.at;
        self.at += 1;
        let event = self.rules.event;
        let line = match self.peek(0) {
            Some(b) if b == event => {
                self.at += 1;
                self.nth(1, start)?
            }
            Some(b'#') => {
                self.at += 1;
                so_far.to_vec()
            }
            Some(b'-') if self.peek(1).is_some_and(|b| b.is_ascii_digit()) => {
                self.at += 1;
                let back = self.number().unwrap_or(0);
                self.nth(back, start)?
            }
            Some(b'0'..=b'9') => {
                let number = self.number().unwrap_or(0);
                let index = number.checked_sub(self.history.base());
                let index = index.filter(|&i| i < self.place);
                let text = index.and_then(|i| self.history.text(i));
                text.map(<[u8]>::to_vec)
                    .ok_or_else(|| failed(&self.line[start..self.at], "event not found"))?
            }
            // A word designator alone is one of the last command.
            Some(b':' | b'^' | b'$' | b'*' | b'%') => self.nth(1, start)?,
            Some(b'-') => {
                self.at += 1;
                return Err(failed(&self.line[start..self.at], "event not found"));
            }
            Some(b'?') => self.contained(start)?,
            _ => self.begun(start)?,
        };
        self.words_of(line, start)
    }

    /// The command that many places back.
    fn nth(&self, back: usize, start: usize) -> Result<Vec<u8>, Failed> {
        let index = self.place.checked_sub(back).filter(|_| back > 0);
        let text = index.and_then(|index| self.history.text(index));
        text.map(<[u8]>::to_vec)
            .ok_or_else(|| failed(&self.line[start..self.at], "event not found"))
    }

    /// `!string`: the last command that starts with this.
    fn begun(&mut self, start: usize) -> Result<Vec<u8>, Failed> {
        let from = self.at;
        while let Some(b) = self.peek(0) {
            if ends_word(b) || b == b':' || b == b'"' && self.quoted {
                break;
            }
            if self.at > from && matches!(b, b'^' | b'$' | b'*' | b'%') {
                break;
            }
            self.at += 1;
        }
        let wanted = &self.line[from..self.at];
        if wanted.is_empty() {
            return Err(failed(&self.line[start..self.at], "event not found"));
        }
        let mut places = (0..self.place).rev();
        let found = places.find_map(|place| {
            let text = self.history.text(place)?;
            text.starts_with(wanted).then(|| text.to_vec())
        });
        found.ok_or_else(|| failed(&self.line[start..self.at], "event not found"))
    }

    /// `!?string?`: the last command that has this.
    fn contained(&mut self, start: usize) -> Result<Vec<u8>, Failed> {
        self.at += 1;
        let from = self.at;
        while self.peek(0).is_some_and(|b| b != b'?' && b != b'\n') {
            self.at += 1;
        }
        let mut wanted = self.line[from..self.at].to_vec();
        if self.peek(0) == Some(b'?') {
            self.at += 1;
        }
        if wanted.is_empty() {
            wanted = self.memory.searched.clone().unwrap_or_default();
        }
        let error = || failed(&self.line[start..self.at], "event not found");
        if wanted.is_empty() {
            return Err(error());
        }
        let has = |text: &&[u8]| text.windows(wanted.len()).any(|part| part == wanted);
        let mut places = (0..self.place).rev();
        let found = places.find_map(|place| self.history.text(place).filter(|text| has(text)));
        let found = found.ok_or_else(error)?.to_vec();
        // The search went backward, so it is the last word that has it.
        let mut list = words(&found, self.rules.comment).into_iter();
        let word = list.rfind(|word| has(&&word[..]));
        self.memory.found = word;
        self.memory.searched = Some(wanted);
        Ok(found)
    }

    /// Take the words that a designator names, and change them.
    fn words_of(&mut self, line: Vec<u8>, start: usize) -> Result<Vec<u8>, Failed> {
        let from = self.at;
        let colon = self.peek(0) == Some(b':');
        let designator = self.peek(usize::from(colon));
        let names = match designator {
            Some(b'^' | b'$' | b'*' | b'%' | b'-') => true,
            Some(b'0'..=b'9') => colon,
            _ => false,
        };
        let mut chosen = vec![line];
        if names {
            self.at += usize::from(colon);
            let all = words(&chosen[0], self.rules.comment);
            if all.is_empty() && designator == Some(b'$') {
                // A line without words is the last one itself.
                self.at += 1;
                return self.modify(chosen, start);
            }
            let range = self.range(all.len());
            let bad = |reader: &Self| failed(&reader.line[from..reader.at], "bad word specifier");
            chosen = match range {
                None => return Err(bad(self)),
                Some(Chosen::Found) => {
                    let found = self.memory.found.clone();
                    vec![found.ok_or_else(|| bad(self))?]
                }
                Some(Chosen::Words(first, last)) => {
                    // `*` of a command without arguments is nothing.
                    if first > last {
                        Vec::new()
                    } else {
                        all.get(first..=last).ok_or_else(|| bad(self))?.to_vec()
                    }
                }
            };
        }
        self.modify(chosen, start)
    }

    /// Read the numbers of the words. `None` is an error.
    fn range(&mut self, count: usize) -> Option<Chosen> {
        let last = count.saturating_sub(1);
        let first = match self.peek(0)? {
            b'%' => {
                self.at += 1;
                return Some(Chosen::Found);
            }
            b'*' => {
                self.at += 1;
                return Some(Chosen::Words(1, last));
            }
            b'$' => {
                self.at += 1;
                return Some(Chosen::Words(last, last));
            }
            b'^' => {
                self.at += 1;
                1
            }
            b'-' => 0,
            _ => self.number()?,
        };
        match self.peek(0) {
            Some(b'*') => {
                self.at += 1;
                (first <= last).then_some(Chosen::Words(first, last))
            }
            Some(b'-') => {
                self.at += 1;
                let end = match self.peek(0) {
                    Some(b'$') => {
                        self.at += 1;
                        last
                    }
                    Some(b'^') => {
                        self.at += 1;
                        1
                    }
                    Some(b'0'..=b'9') => self.number()?,
                    // `x-` leaves the last word out, also where it is `x`.
                    _ => {
                        return match last.checked_sub(1) {
                            Some(end) => (first <= last).then_some(Chosen::Words(first, end)),
                            None => (first == 0).then_some(Chosen::Words(1, 0)),
                        };
                    }
                };
                (first <= end && end <= last).then_some(Chosen::Words(first, end))
            }
            _ => (first <= last).then_some(Chosen::Words(first, first)),
        }
    }

    /// Apply the modifiers after a colon.
    fn modify(&mut self, words: Vec<Vec<u8>>, start: usize) -> Result<Vec<u8>, Failed> {
        let mut text = words.join(&b' ');
        let mut quoted = 0;
        while self.peek(0) == Some(b':') {
            let from = self.at;
            let Some(mut letter) = self.peek(1) else {
                break;
            };
            self.at += 2;
            let (mut everywhere, mut each) = (false, false);
            while matches!(letter, b'g' | b'a' | b'G') {
                everywhere |= letter != b'G';
                each |= letter == b'G';
                letter = self.peek(0).unwrap_or(0);
                self.at += 1;
            }
            let slash = text.iter().rposition(|&b| b == b'/');
            let dot = text.iter().rposition(|&b| b == b'.');
            match letter {
                b'h' => text.truncate(slash.unwrap_or(text.len())),
                b't' => {
                    text.drain(..slash.map_or(0, |i| i + 1));
                }
                b'r' => text.truncate(dot.unwrap_or(text.len())),
                b'e' => {
                    text.drain(..dot.unwrap_or(0));
                }
                b'p' => self.only_shown = true,
                b'q' | b'x' => quoted = letter,
                b's' | b'&' => {
                    if letter == b's' {
                        self.read_change();
                    }
                    let Some((old, new)) = self.memory.change.clone() else {
                        let own = &self.line[from..self.at.min(self.line.len())];
                        return Err(failed(own, "no previous substitution"));
                    };
                    let changed = if each {
                        let mut any = false;
                        let words = split_words(&text).into_iter().map(|word| {
                            let changed = substitute(&word, &old, &new, everywhere);
                            any |= changed.is_some();
                            changed.unwrap_or(word)
                        });
                        let text = words.collect::<Vec<_>>().concat();
                        any.then_some(text)
                    } else {
                        substitute(&text, &old, &new, everywhere)
                    };
                    let Some(changed) = changed else {
                        let own = &self.line[from..self.at.min(self.line.len())];
                        return Err(failed(own, "substitution failed"));
                    };
                    text = changed;
                }
                _ => {
                    let own = &self.line[from + 1..self.at.min(self.line.len())];
                    let _ = start;
                    return Err(failed(own, "unrecognized history modifier"));
                }
            }
        }
        Ok(match quoted {
            b'q' => single_quoted(&text),
            b'x' => {
                // Each blank ends a word here, which can be empty.
                let words: Vec<_> = text.split(|&b| is_blank(b)).map(single_quoted).collect();
                words.join(&b' ')
            }
            _ => text,
        })
    }

    /// Read `/old/new/` with any delimiter.
    fn read_change(&mut self) {
        let Some(delimiter) = self.peek(0) else {
            return;
        };
        self.at += 1;
        let side = |reader: &mut Self| {
            let mut text = Vec::new();
            while let Some(b) = reader.peek(0) {
                if b == delimiter || b == b'\n' {
                    break;
                }
                reader.at += 1;
                match reader.peek(0) {
                    Some(next) if b == b'\\' && next == delimiter => {
                        text.push(next);
                        reader.at += 1;
                    }
                    _ => text.push(b),
                }
            }
            if reader.peek(0) == Some(delimiter) {
                reader.at += 1;
            }
            text
        };
        let mut old = side(self);
        let raw = side(self);
        if old.is_empty() {
            let last = self.memory.change.as_ref().map(|(old, _)| old.clone());
            let last = last.or_else(|| self.memory.searched.clone());
            old = last.unwrap_or_default();
        }
        // `&` stands for the old text.
        let mut new = Vec::new();
        let mut bytes = raw.iter().copied().peekable();
        while let Some(b) = bytes.next() {
            match b {
                b'\\' if bytes.next_if_eq(&b'&').is_some() => new.push(b'&'),
                b'&' => new.extend(&old),
                _ => new.push(b),
            }
        }
        if !old.is_empty() {
            self.memory.change = Some((old, new));
        }
    }
}

enum Chosen {
    Words(usize, usize),
    /// `%`: the word that the last search found.
    Found,
}

/// The words of a text and the blanks between them.
fn split_words(text: &[u8]) -> Vec<Vec<u8>> {
    let mut parts = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let end = if is_blank(text[i]) {
            let blanks = text[i..].iter().take_while(|b| is_blank(**b));
            i + blanks.count()
        } else {
            word_end(text, i).max(i + 1)
        };
        parts.push(text[i..end].to_vec());
        i = end;
    }
    parts
}

fn substitute(text: &[u8], old: &[u8], new: &[u8], everywhere: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut any = false;
    while !any || everywhere {
        let Some(i) = rest.windows(old.len()).position(|part| part == old) else {
            break;
        };
        out.extend(&rest[..i]);
        out.extend(new);
        rest = &rest[i + old.len()..];
        any = true;
    }
    out.extend(rest);
    any.then_some(out)
}

fn single_quoted(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &b in text {
        if b == b'\'' {
            out.extend(b"'\\''");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Entry;

    fn list(lines: &[&str]) -> History {
        let mut history = History::default();
        for line in lines {
            history.push(Entry::new(line.as_bytes(), None));
        }
        history
    }

    /// Each case is one of the manual's, or what the reference makes of it.
    #[test]
    fn events_words_and_modifiers() {
        let history = list(&["echo a/b.c d 'e f'", "ls -l x y z", "make"]);
        let mut memory = Memory::default();
        let mut get = |line: &str| {
            let rules = Rules::default();
            let found = expand(line.as_bytes(), &history, history.len(), &mut memory, rules);
            let text = found.map_or_else(|error| error, |found| found.text);
            String::from_utf8_lossy(&text).into_owned()
        };
        let cases = [
            ("!!", "make"),
            ("!1", "echo a/b.c d 'e f'"),
            ("!-2:$", "z"),
            ("!ls:2-3", "x y"),
            ("!ec:1:h !ec:1:t !ec:1:r !ec:1:e", "a b.c a/b .c"),
            ("!?b.c?:%", "a/b.c"),
            ("!ec:$", "'e f'"),
            ("!ls*", "-l x y z"),
            ("!ls:s/x/Q&/", "ls -l Qx y z"),
            ("echo '!!' \\!x \"a!\" ! a", "echo '!!' \\!x \"a!\" ! a"),
            ("x !#", "x x "),
            ("!no", "!no: event not found"),
            ("!ls:9", ":9: bad word specifier"),
            ("x!make:-", "x"),
            ("!make:1-", ":1-: bad word specifier"),
            ("!ls:s/no/a/", ":s/no/a/: substitution failed"),
        ];
        for (line, wanted) in cases {
            assert_eq!(get(line), wanted, "{line}");
        }
    }
}
