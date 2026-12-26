//! Completion at the prompt with the specifications of `complete`: which
//! command the cursor is in, its words, and what the editor makes of them.
use crate::{
    ast::Bytes,
    complete::{after_braces, is_assignment, is_directory, unquoted, Place, Word, Words, BREAKS},
    compspec::{How, Made, Scene, Spec, DEFAULT, EMPTY, INITIAL},
    shell::{Flow, Shell, Unwind},
    toggles::Toggle,
};
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    expansion::after_quoted,
};
use std::{ops::Range, rc::Rc};

/// How often a function can ask to look for its command again.
const MOST_TRIES: usize = 32;

/// The reserved words that a command can follow.
const PREFIXES: [&[u8]; 11] = [
    b"if", b"then", b"else", b"elif", b"while", b"until", b"do", b"{", b"!", b"time", b"coproc",
];

/// The simple command around the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct Around {
    /// Where its name is. It is empty where one can start.
    name: Range<usize>,
    end: usize,
}

/// The commands of one level of a line: the line itself, or what a
/// substitution or a subshell has.
#[derive(Default)]
struct Level {
    name: Option<Range<usize>>,
    /// Where the current word starts.
    word: Option<usize>,
    /// Whether a double quote is open.
    double: bool,
    /// Whether the next word belongs to a redirection.
    redirects: bool,
    /// The character that ends the level.
    close: Option<u8>,
    /// It has words, and no commands.
    data: bool,
}

impl Level {
    fn new(close: u8, data: bool) -> Self {
        Self {
            close: Some(close),
            data,
            ..Self::default()
        }
    }

    fn end_word(&mut self, line: &[u8], at: usize) {
        let Some(start) = self.word.take() else {
            return;
        };
        let word = &line[start..at];
        let number = word.iter().all(u8::is_ascii_digit)
            && line.get(at).is_some_and(|b| matches!(b, b'<' | b'>'));
        if std::mem::take(&mut self.redirects) || number || self.name.is_some() {
            return;
        }
        if !is_assignment(word) && !PREFIXES.contains(&word) {
            self.name = Some(start..at);
        }
    }

    fn end_command(&mut self) {
        (self.name, self.redirects) = (None, false);
    }
}

impl Around {
    fn find(line: &[u8], point: usize) -> Option<Self> {
        let mut levels = vec![Level::default()];
        // The level of the cursor, once the scan is there.
        let mut own = None;
        let mut at = 0;
        let mut end = line.len();
        while at < line.len() {
            let depth = levels.len();
            if at >= point {
                own.get_or_insert(depth);
            }
            let level = levels.last_mut()?;
            let next = line.get(at + 1).copied();
            let b = line[at];
            let opens = b == b'$' && next == Some(b'(');
            if opens || b == b'`' && level.close != Some(b'`') {
                level.word.get_or_insert(at);
                levels.push(Level::new(if opens { b')' } else { b'`' }, false));
                at += if opens { 2 } else { 1 };
                continue;
            }
            if level.double {
                match b {
                    b'\\' => at += 1,
                    b'"' => level.double = false,
                    _ => {}
                }
                at += 1;
                continue;
            }
            match b {
                b'\\' | b'\'' => {
                    level.word.get_or_insert(at);
                    at = after_quoted(line, at);
                    continue;
                }
                b'"' => {
                    level.word.get_or_insert(at);
                    level.double = true;
                }
                b'$' if next == Some(b'{') => {
                    level.word.get_or_insert(at);
                    at = after_braces(line, at);
                    continue;
                }
                b' ' | b'\t' => level.end_word(line, at),
                b'<' | b'>' => {
                    level.end_word(line, at);
                    let rest = line[at + 1..].iter();
                    at += rest.take_while(|b| b"<>&|".contains(b)).count();
                    level.redirects = true;
                }
                b'&' if next == Some(b'>') => level.end_word(line, at),
                b';' | b'|' | b'&' | b'\n' => {
                    level.end_word(line, at);
                    if own == Some(depth) {
                        end = at;
                        break;
                    }
                    level.end_command();
                }
                b'(' if next == Some(b')') => {
                    // The body of a function comes next.
                    level.end_word(line, at);
                    level.end_command();
                    at += 1;
                }
                b'(' => {
                    let starts = level.name.is_none() && level.word.is_none() && !level.data;
                    let process = std::mem::take(&mut level.redirects);
                    levels.push(Level::new(b')', !starts && !process));
                }
                b')' | b'`' => {
                    level.end_word(line, at);
                    if own == Some(depth) {
                        end = at;
                        break;
                    }
                    if level.close == Some(b) {
                        levels.pop();
                    } else {
                        // After the pattern of `case` comes a command.
                        level.end_command();
                    }
                }
                _ => {
                    level.word.get_or_insert(at);
                }
            }
            at += 1;
        }
        levels.truncate(own.unwrap_or(levels.len()));
        let level = levels.last_mut()?;
        let (word, target) = (level.word, level.redirects);
        level.end_word(line, end);
        if level.data {
            return None;
        }
        let name = match (level.name.clone(), word) {
            (Some(name), _) if name.start <= point => name,
            // It can still become the name of a command.
            (None, Some(start)) if !target && PREFIXES.contains(&&line[start..end]) => start..end,
            (None, Some(_)) => return None,
            (None, None) if target => return None,
            _ => point..point,
        };
        Some(Self {
            end: end.max(name.end),
            name,
        })
    }

    /// Whether a word that starts here is the name of a command.
    pub fn starts_command(line: &[u8], start: usize) -> bool {
        let found = Self::find(line, line.len());
        found.is_some_and(|own| own.is_initial(line.len()) && own.name.start == start)
    }

    /// Whether the cursor is where the name of the command is.
    fn is_initial(&self, point: usize) -> bool {
        point <= self.name.end
    }
}

/// The words of a command as `COMP_WORDS` has them. A run of the characters
/// that end a word is a word itself.
fn split(line: &[u8], breaks: &[u8]) -> Vec<Range<usize>> {
    let blank = |b: u8| matches!(b, b' ' | b'\t' | b'\n');
    let ends = |b: u8| {
        !blank(b) && !matches!(b, b'"' | b'\'') && (breaks.contains(&b) || b"<>&|;()".contains(&b))
    };
    let mut words = Vec::new();
    let mut at = 0;
    while at < line.len() {
        if blank(line[at]) {
            at += 1;
            continue;
        }
        let start = at;
        if ends(line[at]) {
            while at < line.len() && ends(line[at]) {
                at += 1;
            }
        } else {
            while at < line.len() && !blank(line[at]) && !ends(line[at]) {
                at = match line[at..] {
                    [b'$', b'{', ..] => after_braces(line, at),
                    _ => after_quoted(line, at),
                };
            }
        }
        words.push(start..at);
    }
    words
}

/// The word that the keys complete.
struct Target {
    /// The name of the specification, and of the command.
    spec: Bytes,
    name: Bytes,
    /// The command, and the place of the cursor in it.
    line: Bytes,
    point: usize,
}

impl Shell {
    fn breaks(&self) -> Bytes {
        let breaks = self.value(b"COMP_WORDBREAKS");
        breaks.unwrap_or_else(|| BREAKS.to_vec())
    }

    fn target(&self, line: &[u8], point: usize) -> Option<(Target, Rc<Spec>)> {
        if !self.toggles.is(Toggle::ProgComp) || self.specs.is_empty() {
            return None;
        }
        let special = |name: &[u8], line: &[u8], point| {
            let target = Target {
                spec: name.to_vec(),
                name: name.to_vec(),
                line: line.to_vec(),
                point,
            };
            Some((target, self.specs.get(name)?))
        };
        if line.is_empty() {
            return special(EMPTY, b"", 0).or_else(|| special(INITIAL, b"", 0));
        }
        let mut line = line.to_vec();
        let mut point = point;
        // Each alias counts once.
        let mut seen: Vec<Bytes> = Vec::new();
        loop {
            let around = Around::find(&line, point)?;
            let start = around.name.start;
            let own = &line[start..around.end];
            if around.is_initial(point) {
                return special(INITIAL, own, point - start);
            }
            let name = line[around.name.clone()].to_vec();
            let target = |spec: &[u8]| Target {
                spec: spec.to_vec(),
                name: name.clone(),
                line: own.to_vec(),
                point: point - start,
            };
            if let Some(spec) = self.specs.find(&name) {
                return Some((target(&name), spec));
            }
            if let Some(spec) = self.specs.get(DEFAULT) {
                return Some((target(DEFAULT), spec));
            }
            let expands = self.toggles.is(Toggle::ProgCompAlias) && !seen.contains(&name);
            let value = self.aliases.get(&name).filter(|_| expands)?.clone();
            point = point - name.len() + value.len();
            line.splice(around.name, value);
            seen.push(name);
        }
    }

    /// Whether the completion of this word starts with `complete`.
    pub fn is_programmed(&self, line: &[u8], point: usize) -> bool {
        self.target(line, point).is_some()
    }

    /// Find what a word of the line can be, with the functions and commands
    /// of the user. The editor and the history are back in the shell.
    pub fn programmed(
        &mut self,
        line: &[u8],
        point: usize,
        key: u8,
        how: u8,
    ) -> Flow<Option<Matches>> {
        match self.try_programmed(line, point, key, how) {
            Err(unwind @ (Unwind::Exit | Unwind::Interrupt)) => Err(unwind),
            Err(_) => {
                self.specs.complained = true;
                Ok(None)
            }
            result => result,
        }
    }

    fn try_programmed(
        &mut self,
        line: &[u8],
        point: usize,
        key: u8,
        how: u8,
    ) -> Flow<Option<Matches>> {
        let settings = self.typing.editor.settings.clone();
        let breaks = self.breaks();
        let mut place = Place::find(&line[..point], &breaks);
        if let Some((_, at)) = place.quote.filter(|(_, at)| *at > place.start) {
            // Text before the quote is no part of the word.
            place.start = at;
            place.tail = place.tail.max(at);
        }
        let after_at = place.quote.is_none() && line[..place.start].ends_with(b"@");
        place.start -= usize::from(after_at);
        let skip = usize::from(place.quote.is_some_and(|(_, at)| at == place.start));
        let word = line[(place.start + skip).min(point)..point].to_vec();
        let mut last: Option<Rc<Spec>> = None;
        for _ in 0..=MOST_TRIES {
            let Some((target, spec)) = self.target(line, point) else {
                let mut words = Words {
                    shell: self,
                    command: true,
                    bare: false,
                };
                return Ok(words.matches(line, point, Kind::Any, &settings));
            };
            if last.is_some_and(|last| Rc::ptr_eq(&last, &spec)) {
                // The function found nothing new.
                return Ok(None);
            }
            let mut words = split(&target.line, &breaks);
            let at = target.point;
            let mut current = words.iter().position(|word| at <= word.end);
            if current.is_none() {
                // A new word starts at the end.
                current = Some(words.len());
                words.push(at..at);
            }
            if target.line.is_empty() {
                (words, current) = (Vec::new(), None);
            }
            let words = words.into_iter();
            let words: Vec<_> = words.map(|word| target.line[word].to_vec()).collect();
            let before = current.and_then(|own| words.get(own.saturating_sub(1)));
            let scene = Scene {
                before: before.cloned().unwrap_or_default(),
                name: target.name.clone(),
                word: word.clone(),
                quote: place.quote.map(|(quote, _)| quote),
                point: self.charset().units(&target.line[..at]).count(),
                line: target.line,
                key,
                how,
                words,
                current,
                typed: true,
            };
            let own = self.generate(&target.spec, &spec, &scene)?;
            if !own.again {
                return Ok(self.matched(line, point, place, word, own));
            }
            last = Some(spec);
        }
        let name = self.target(line, point).map(|(target, _)| target.name);
        let subject = [b"warning: completion: ", &name.unwrap_or_default()[..]].concat();
        self.complain(&[&subject, &b": possible retry loop"[..]].concat());
        Ok(None)
    }

    /// Write a message below the line of the editor.
    pub fn complain(&mut self, message: &[u8]) {
        self.error_text(&[b"\n", &self.located(message)[..]].concat());
        self.specs.complained = true;
    }

    /// What a word that is no command completes to without a specification,
    /// unless that is only the start of a file.
    pub fn usual_words(&mut self, word: &[u8]) -> Vec<Bytes> {
        let settings = self.typing.editor.settings.clone();
        let mut words = Words {
            shell: self,
            command: word.starts_with(b"$("),
            bare: false,
        };
        let found = words.matches(word, word.len(), Kind::Any, &settings);
        let Some(found) = found.filter(|found| !found.files || found.pattern) else {
            return Vec::new();
        };
        let start = &word[..found.start];
        if !start.is_empty() && !start.starts_with(b"$(") {
            return Vec::new();
        }
        let whole = |name: &Bytes| [start, &found.head[..], name].concat();
        found.names.iter().map(whole).collect()
    }

    /// Give the editor the words that a specification made.
    fn matched(
        &mut self,
        line: &[u8],
        point: usize,
        place: Place,
        typed: Bytes,
        mut made: Made,
    ) -> Option<Matches> {
        let settings = self.typing.editor.settings.clone();
        if made.files {
            self.drop_ignored(&mut made.names);
        }
        if !made.is(How::NoSort) {
            made.names.sort_unstable();
            made.names.dedup();
        }
        if made.names.is_empty() {
            let mut words = Words {
                shell: self,
                command: true,
                bare: false,
            };
            let mut find = |kind| {
                let found = words.matches(line, point, kind, &settings);
                found.filter(|found| !found.names.is_empty())
            };
            let own = made.is(How::BashDefault).then(|| find(Kind::Any)).flatten();
            let own = own.filter(|found| !found.files || found.pattern);
            let files = || made.is(How::Default).then(|| find(Kind::Files)).flatten();
            let mut found = own.or_else(files)?;
            // A directory has its slash all the same, but not in a variable.
            if made.is(How::NoSpace) && (found.suffix == b" " || found.is_variable()) {
                found.suffix.clear();
            }
            return Some(found);
        }
        if matches!(&made.names[..], [name] if name.is_empty()) {
            // It does not take the text away.
            made.names = vec![typed];
            made.options |= 1 << How::NoQuote as u8;
        }
        let line = &line[..point];
        let raw = &line[place.start..place.tail];
        let shown = unquoted(raw);
        let word = Word::new(line, place, &settings);
        let inside = made.files
            && !shown.is_empty()
            && made.names.iter().all(|name| name.starts_with(&shown));
        let mut found = if inside {
            // The start of the word stays as it was typed.
            let (head, directory) = word.directory(self);
            let names = made.names.iter().map(|name| name[shown.len()..].to_vec());
            Matches {
                head,
                directory,
                ..word.matches(names.collect(), b" ")
            }
        } else {
            word.whole(std::mem::take(&mut made.names))
        };
        found.files = made.files;
        found.ready = !made.files || made.is(How::NoQuote);
        if made.files {
            word.finish(&mut found);
        } else if let [name] = &found.names[..] {
            let home = name.strip_prefix(b"~").filter(|user| !user.contains(&b'/'));
            let home = home.and_then(bu_sys::shell::home_directory);
            if home.is_some_and(|home| is_directory(&home)) {
                found.suffix = b"/".to_vec();
            }
        }
        if made.is(How::NoSpace) && found.suffix == b" " {
            found.suffix.clear();
        }
        let words = Words {
            shell: self,
            command: true,
            bare: false,
        };
        words.unquote_events(line, point, &mut found);
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    use super::{split, Around, BREAKS};

    /// A line with `|` in place of the cursor.
    fn cut(text: &str) -> (Vec<u8>, usize) {
        let point = text.find('^').unwrap_or(text.len());
        (text.replace('^', "").into_bytes(), point)
    }

    #[test]
    fn the_command_around_the_cursor_is_found() {
        let cases = [
            ("foo a^", "foo a"),
            ("x=1 foo a^", "foo a"),
            ("a; foo b^; c", "foo b"),
            ("a | foo b^ | c", "foo b "),
            (">x foo a^", "foo a"),
            ("2>x foo a^", "foo a"),
            ("foo a &>b^", "foo a &>b"),
            ("echo $(foo a^)", "foo a"),
            ("echo $(foo a) b^", "echo $(foo a) b"),
            ("echo \"$(foo 'a b)' c^", "foo 'a b)' c"),
            ("echo `foo a^`", "foo a"),
            ("if foo a^", "foo a"),
            ("f() { foo a^; }", "foo a"),
            ("case x in x) foo a^;;", "foo a"),
            ("(foo a^)", "foo a"),
            ("foo ${a b}^ c", "foo ${a b} c"),
            ("foo 'a; b^'; c", "foo 'a; b'"),
            ("fo^o a", "foo a"),
        ];
        for (text, expected) in cases {
            let (line, point) = cut(text);
            let around =
                Around::find(&line, point).map(|own| line[own.name.start..own.end].to_vec());
            assert_eq!(around, Some(expected.as_bytes().to_vec()), "{text}");
        }
        for text in ["x=(foo a", "x=a", ">", ">a", "a=1 b="] {
            assert_eq!(Around::find(text.as_bytes(), text.len()), None, "{text}");
        }
        assert!(Around::find(b"a; ", 3).is_some_and(|own| own.is_initial(3)));
    }

    #[test]
    fn a_command_splits_at_its_breaks() {
        let line = b"foo --a=b::c 2>x 'd e' $(f g) h\\ i";
        let words = split(line, BREAKS);
        let words: Vec<_> = words.into_iter().map(|own| &line[own]).collect();
        let expected: [&[u8]; 13] = [
            b"foo", b"--a", b"=", b"b", b"::", b"c", b"2", b">", b"x", b"'d e'", b"$(f g)",
            b"h\\ i", b"",
        ];
        assert_eq!(words, expected[..12]);
    }
}
