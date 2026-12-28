//! How the lines of one command become one entry of the history.
use std::collections::VecDeque;

/// What comes between two lines of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Between {
    /// A backslash joins them.
    Nothing,
    Blank,
    Semicolon,
    /// The newline is a part of a word or a here-document, or it ends a
    /// comment.
    Newline,
}

/// What the lines so far leave open.
#[derive(Debug, PartialEq, Eq)]
pub struct Open {
    pub between: Between,
    /// The quote that the next line starts in.
    pub quote: Option<u8>,
    /// Whether the next line is one of a here-document.
    pub document: bool,
    /// Whether the newline between is a part of a word or a here-document.
    pub inside: bool,
    /// Whether the last line ended a here-document.
    pub ended: bool,
    /// Whether the last word is the name after `for` or `select`.
    pub named: bool,
    /// Whether the last line ends with a comment after something else.
    pub commented: bool,
    /// Whether the next line has elements of an array.
    pub elements: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Single,
    /// `$'...'`, where a backslash protects a quote.
    Escaped,
    Double,
    Back,
    /// `$(...)` and `$((...))`.
    Dollar,
    /// `${...}`.
    Brace,
    /// `((...))`.
    Math,
    /// `a=(...)`.
    Array,
    Paren,
    /// `[[ ... ]]`.
    Condition,
    /// `case`, and whether a pattern comes next.
    Case(bool),
}

/// The word or the operator before a newline.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    /// The next line goes on with the same command.
    GoesOn,
    Ends,
    Document,
}

const KEYWORDS: [&[u8]; 9] = [
    b"if", b"then", b"else", b"while", b"until", b"do", b"{", b"!", b"time",
];

/// The lines of a command so far.
pub struct Lines {
    text: Vec<u8>,
    at: usize,
    /// The end of the last expansion or backslash, where the same word can go on.
    joint: usize,
    levels: Vec<Level>,
    /// The commands around the levels that `enter` began.
    outer: Vec<Outer>,
    /// The here-documents that the text does not have yet.
    documents: VecDeque<Document>,
    /// Whether the text goes on with the first of them.
    reading: bool,
    last: Last,
    /// Whether a command can start here.
    starts: bool,
    /// Whether only assignments came before this in a command.
    assigned: bool,
    /// Whether the next word is the file of a redirection, which can come before
    /// the name of a command.
    target: bool,
    /// Words of `for`, `select`, or `case` that are before its `in`.
    names: Option<(usize, bool)>,
    /// The next word is the name of a function, or it can be one of a
    /// coprocess.
    named: Option<bool>,
    /// Whether the last line ends with a comment, and has nothing else.
    commented: bool,
    alone: bool,
    /// Whether empty lines came after such a line.
    parted: bool,
    /// Whether a backslash at the end of the last line joins the next one to it.
    joins: bool,
    /// The line of a here-document that goes on after such a backslash, so far.
    partial: Vec<u8>,
}

/// What a quote or an expansion interrupts, for its end.
struct Outer {
    starts: bool,
    assigned: bool,
    target: bool,
    names: Option<(usize, bool)>,
    named: Option<bool>,
    /// Whether it starts a word.
    whole: bool,
}

/// A here-document that is still to come.
struct Document {
    delimiter: Vec<u8>,
    /// Whether tabs can come before the delimiter.
    tabs: bool,
    /// Whether a quoted delimiter keeps the text as it is.
    exact: bool,
}

impl Default for Lines {
    fn default() -> Self {
        Self {
            text: Vec::new(),
            at: 0,
            joint: 0,
            levels: Vec::new(),
            outer: Vec::new(),
            documents: VecDeque::new(),
            reading: false,
            last: Last::GoesOn,
            starts: true,
            assigned: false,
            target: false,
            names: None,
            named: None,
            commented: false,
            alone: false,
            parted: false,
            joins: false,
            partial: Vec::new(),
        }
    }
}

fn is_meta(b: u8) -> bool {
    b" \t\n;&|()<>".contains(&b)
}

/// Whether a word gives a variable its value.
fn assigns(word: &[u8]) -> bool {
    let name = word.iter().position(|&b| b == b'=').map(|end| &word[..end]);
    name.is_some_and(|name| {
        let name = name.strip_suffix(b"+").unwrap_or(name);
        let element = name.iter().position(|&b| b == b'[' && name.ends_with(b"]"));
        let name = &name[..element.unwrap_or(name.len())];
        let letter = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
        !name.is_empty() && !name[0].is_ascii_digit() && name.iter().all(letter)
    })
}

impl Lines {
    /// Take another line, with its newline.
    pub fn add(&mut self, line: &[u8]) {
        self.text.extend(line);
        let line = line.trim_ascii_start();
        if !line.is_empty() {
            (self.commented, self.parted) = (false, false);
        } else if self.commented {
            (self.commented, self.parted) = (false, true);
        }
        self.alone = line.starts_with(b"#");
        while let Some(b) = self.peek(0) {
            if self.reading {
                if !self.pass_document() {
                    return;
                }
                continue;
            }
            self.joins = false;
            if b == b'\\' && !matches!(self.levels.last(), Some(Level::Single)) {
                self.joins = self.peek(1) == Some(b'\n');
                let whole = self.starts_word();
                if !self.joins && self.in_code() {
                    self.part(whole);
                }
                self.at = (self.at + 2).min(self.text.len());
                if !(self.joins && whole) {
                    self.joint = self.at;
                }
            } else if self.in_code() {
                self.code(b);
            } else {
                self.quoted(b);
            }
        }
    }

    /// What the lines leave open.
    pub fn open(&self) -> Open {
        let quote = match self.levels.last() {
            Some(Level::Single | Level::Escaped) => Some(b'\''),
            Some(Level::Double) => Some(b'"'),
            _ => None,
        };
        let holds = |level: &Level| {
            matches!(
                level,
                Level::Single | Level::Escaped | Level::Double | Level::Back | Level::Dollar
            )
        };
        let inside = self.reading || self.levels.iter().any(holds);
        // Inside quotes and expansions the entry keeps the backslash and the newline.
        let between = if self.joins && !self.levels.iter().any(holds) {
            Between::Nothing
        } else if inside || self.commented || self.levels.contains(&Level::Brace) {
            Between::Newline
        } else if self.parted {
            Between::Blank
        } else {
            match (self.levels.last(), self.last) {
                (Some(Level::Math | Level::Condition | Level::Array), _)
                | (_, Last::GoesOn | Last::Document) => Between::Blank,
                (_, Last::Ends) => Between::Semicolon,
            }
        };
        Open {
            between,
            quote,
            document: self.reading,
            inside,
            ended: !self.reading && self.last == Last::Document,
            named: self.names == Some((1, false)),
            commented: self.commented && !self.alone,
            elements: self.levels.last() == Some(&Level::Array),
        }
    }

    /// Whether the next line can start with the name of a command.
    pub fn starts_command(&self) -> bool {
        match self.levels.last() {
            _ if self.reading => false,
            Some(Level::Case(true)) => true,
            Some(Level::Array | Level::Condition) => false,
            _ => self.in_code() && (self.starts || self.assigned),
        }
    }

    fn peek(&self, n: usize) -> Option<u8> {
        self.text.get(self.at + n).copied()
    }

    fn after(&self, start: &[u8]) -> bool {
        self.text[self.at..].starts_with(start)
    }

    /// Whether this is outside of quotes.
    fn in_code(&self) -> bool {
        !matches!(
            self.levels.last(),
            Some(Level::Single | Level::Escaped | Level::Double | Level::Back | Level::Brace)
        )
    }

    /// Whether no part of a word is right before this.
    fn starts_word(&self) -> bool {
        self.at == 0 || is_meta(self.text[self.at - 1]) && self.at != self.joint
    }

    fn enter(&mut self, level: Level, len: usize) {
        self.outer.push(Outer {
            starts: self.starts,
            assigned: std::mem::take(&mut self.assigned),
            target: std::mem::take(&mut self.target),
            names: self.names.take(),
            named: self.named.take(),
            whole: self.starts_word() || self.peek(0) == Some(b'('),
        });
        self.levels.push(level);
        self.at += len;
        (self.starts, self.last) = (true, Last::GoesOn);
    }

    /// Start a quote or an expansion, which can be inside others.
    fn begins(&mut self, b: u8) -> bool {
        let double = self.levels.last() == Some(&Level::Double);
        match b {
            b'"' => self.enter(Level::Double, 1),
            b'`' => self.enter(Level::Back, 1),
            b'\'' if !double => self.enter(Level::Single, 1),
            b'$' if self.after(b"$'") && !double => self.enter(Level::Escaped, 2),
            b'$' if self.after(b"$((") => {
                self.enter(Level::Dollar, 2);
                self.enter(Level::Math, 1);
            }
            b'$' if self.after(b"$(") => self.enter(Level::Dollar, 2),
            b'$' if self.after(b"${") => self.enter(Level::Brace, 2),
            _ => return false,
        }
        true
    }

    /// Take the end of a level.
    fn leave(&mut self, len: usize) {
        let level = self.levels.pop();
        self.at += len;
        if level == Some(Level::Dollar) {
            self.joint = self.at;
        }
        if let Some(outer) = self.outer.pop() {
            (self.starts, self.assigned, self.target) =
                (outer.starts, outer.assigned, outer.target);
            (self.names, self.named) = (outer.names, outer.named);
            self.part(outer.whole);
        }
    }

    /// Take a part of a word that has no name. Only the first part of one counts as a word.
    fn part(&mut self, whole: bool) {
        if whole {
            self.word(b"");
        } else {
            self.last = Last::Ends;
        }
    }

    fn quoted(&mut self, b: u8) {
        let ends = match self.levels.last() {
            Some(Level::Single | Level::Escaped) => b == b'\'',
            Some(Level::Double) => b == b'"',
            Some(Level::Back) => b == b'`',
            _ => b == b'}',
        };
        let whole = matches!(
            self.levels.last(),
            Some(Level::Single | Level::Escaped | Level::Back)
        );
        if ends {
            self.leave(1);
        } else if whole || !self.begins(b) {
            self.at += 1;
        }
    }

    /// A word ended, or a part of one.
    fn word(&mut self, word: &[u8]) {
        if std::mem::take(&mut self.target) {
            self.last = Last::Ends;
            return;
        }
        let starts = std::mem::replace(&mut self.starts, false);
        self.last = Last::Ends;
        // The rest of a word after a quote has no name.
        if !word.is_empty() {
            self.assigned = (starts || self.assigned) && assigns(word);
        }
        if let Some(function) = self.named.take() {
            if function || !KEYWORDS.contains(&word) {
                // A compound command can come after the name.
                self.starts = true;
                if function {
                    self.last = Last::GoesOn;
                }
                return;
            }
        }
        if let Some((words, case)) = &mut self.names {
            *words += 1;
            if *words == 1 {
                if *case {
                    self.last = Last::GoesOn;
                }
                return;
            }
            let case = *case;
            self.names = None;
            if word == b"in" {
                self.last = Last::GoesOn;
                if case {
                    self.levels.push(Level::Case(true));
                }
                return;
            }
        }
        match word {
            b"esac" if matches!(self.levels.last(), Some(Level::Case(_))) => {
                self.levels.pop();
            }
            _ if !starts => {}
            b"for" | b"select" => self.names = Some((0, false)),
            b"case" => self.names = Some((0, true)),
            b"function" | b"coproc" => {
                self.named = Some(word == b"function");
                self.starts = true;
            }
            b"[[" => self.levels.push(Level::Condition),
            b"elif" => self.starts = true,
            _ if KEYWORDS.contains(&word) => (self.last, self.starts) = (Last::GoesOn, true),
            _ => {}
        }
    }

    /// Take what is next outside of quotes.
    fn code(&mut self, b: u8) {
        let level = self.levels.last().copied();
        let word_starts = self.starts_word();
        match b {
            b' ' | b'\t' => self.at += 1,
            b'\n' => {
                self.at += 1;
                if self.last == Last::Ends {
                    (self.starts, self.assigned) = (true, false);
                }
                self.reading = !self.documents.is_empty();
                self.joins = false;
            }
            b'#' if word_starts && level != Some(Level::Math) => {
                self.commented = true;
                let rest = &self.text[self.at..];
                let end = rest.iter().position(|&b| b == b'\n');
                self.at += end.unwrap_or(rest.len());
            }
            b'(' if level == Some(Level::Case(true)) => self.at += 1,
            b'(' if self.at > 0 && self.text[self.at - 1] == b'=' => self.enter(Level::Array, 1),
            b'(' if self.after(b"()") => {
                self.at += 2;
                (self.last, self.starts) = (Last::GoesOn, true);
            }
            b'(' if self.after(b"((") && level != Some(Level::Math) => self.enter(Level::Math, 2),
            b'(' => self.enter(Level::Paren, 1),
            b')' => match level {
                Some(Level::Case(true)) => {
                    self.levels.pop();
                    self.levels.push(Level::Case(false));
                    self.at += 1;
                    (self.starts, self.last) = (true, Last::GoesOn);
                }
                Some(Level::Math) => {
                    let outer = self.levels.iter().rev().nth(1);
                    let two = self.after(b"))") && outer != Some(&Level::Dollar);
                    self.leave(if two { 2 } else { 1 });
                }
                Some(Level::Paren | Level::Dollar | Level::Array) => self.leave(1),
                _ => self.at += 1,
            },
            b'<' if self.after(b"<<<") => (self.at, self.target) = (self.at + 3, true),
            b'<' if self.after(b"<<") && !self.counts() => self.document(),
            b'<' | b'>' => {
                self.at += 1;
                self.at += usize::from(matches!(self.peek(0), Some(b'&' | b'|' | b'>')));
                // A substitution of a process is a word itself.
                let compares = level == Some(Level::Condition) || self.counts();
                self.target |= !compares && self.peek(0) != Some(b'(');
            }
            b'&' if self.after(b"&>") => (self.at, self.target) = (self.at + 2, true),
            b';' | b'&' | b'|' => self.operator(),
            _ if self.begins(b) => {}
            _ => {
                let rest = &self.text[self.at..];
                let ends = |b: &u8| is_meta(*b) || b"'\"`$\\".contains(b);
                let end = rest[1..].iter().position(ends);
                let word = rest[..end.map_or(rest.len(), |i| i + 1)].to_vec();
                self.at += word.len();
                if level == Some(Level::Condition) {
                    if word == *b"]]" {
                        self.levels.pop();
                        self.last = Last::Ends;
                    }
                } else if word_starts && !self.numbers_a_file(&word) {
                    self.word(&word);
                }
            }
        }
    }

    /// Whether this word before the present place is the number of a redirection.
    fn numbers_a_file(&self, word: &[u8]) -> bool {
        matches!(self.peek(0), Some(b'<' | b'>')) && word.iter().all(u8::is_ascii_digit)
    }

    /// Whether this is in an arithmetic expression.
    fn counts(&self) -> bool {
        let mut levels = self.levels.iter().rev();
        levels.find(|level| **level != Level::Paren) == Some(&Level::Math)
    }

    fn operator(&mut self) {
        let two = [&b"&&"[..], b"||", b";;", b";&", b"|&"];
        let len = if self.after(b";;&") {
            3
        } else {
            1 + usize::from(two.iter().any(|two| self.after(two)))
        };
        let operator = self.text[self.at..self.at + len].to_vec();
        self.last = if operator == *b"|&" {
            Last::Ends
        } else {
            Last::GoesOn
        };
        (self.starts, self.assigned) = (true, false);
        if operator.starts_with(b";;") || operator == *b";&" {
            if let Some(Level::Case(pattern)) = self.levels.last_mut() {
                *pattern = true;
            }
        }
        self.at += len;
    }

    /// Take the operator of a here-document and its delimiter.
    fn document(&mut self) {
        self.at += 2;
        let tabs = self.peek(0) == Some(b'-');
        self.at += usize::from(tabs);
        while matches!(self.peek(0), Some(b' ' | b'\t')) {
            self.at += 1;
        }
        let mut word = Vec::new();
        let mut quote = None;
        let start = self.at;
        while let Some(b) = self.peek(0) {
            match quote {
                None if is_meta(b) => break,
                None if matches!(b, b'\'' | b'"') => quote = Some(b),
                Some(own) if own == b => quote = None,
                _ if b == b'\\' && quote != Some(b'\'') => {
                    word.extend(self.peek(1));
                    self.at += 1;
                }
                _ => word.push(b),
            }
            self.at += 1;
        }
        self.at = self.at.min(self.text.len());
        let exact = self.text[start..self.at]
            .iter()
            .any(|b| b"'\"\\".contains(b));
        self.documents.push_back(Document {
            delimiter: word,
            tabs,
            exact,
        });
        self.last = Last::Ends;
    }

    /// Pass a line of a here-document. The result is false if the text has no
    /// whole one.
    fn pass_document(&mut self) -> bool {
        let rest = &self.text[self.at..];
        let Some(end) = rest.iter().position(|&b| b == b'\n') else {
            return false;
        };
        let mut line = &rest[..end];
        let slashes = line.iter().rev().take_while(|&&b| b == b'\\').count();
        let ends = self.documents.front().is_none_or(|document| {
            if !self.joins {
                self.partial.clear();
            }
            self.joins = !document.exact && slashes % 2 == 1;
            // As in the parser, the joined line has no tabs before it, and can be the end.
            let tabs = document.tabs && self.partial.is_empty();
            while let (true, Some(rest)) = (tabs, line.strip_prefix(b"\t")) {
                line = rest;
            }
            let own = line.len() - usize::from(self.joins);
            self.partial.extend_from_slice(&line[..own]);
            !self.joins && self.partial == document.delimiter
        });
        self.at += end + 1;
        if ends {
            self.documents.pop_front();
            self.reading = !self.documents.is_empty();
            (self.last, self.starts) = (Last::Document, true);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Between, Lines};

    #[test]
    fn lines_join_as_the_language_allows() {
        use Between::{Blank, Newline, Nothing, Semicolon};
        let cases = [
            ("for i in 1 2\n", Semicolon),
            ("if false; then :; elif\n", Semicolon),
            ("if\n", Blank),
            ("{ time\n", Blank),
            ("case a\n", Blank),
            ("case a in\n", Blank),
            ("case a in\na)\n", Blank),
            ("case a in (a)\n:;&\n", Blank),
            ("{ (:)\n", Semicolon),
            ("{ echo do\n", Semicolon),
            ("f()\n", Blank),
            ("x=(1 2\n", Blank),
            ("[[ a &&\n", Blank),
            ("((1+\n", Blank),
            ("{ ((1<<2))\n", Semicolon),
            ("[[ a < b ]] && if\n", Blank),
            ("{ echo $((1<<2)) $(( (1<<2) ))\n", Semicolon),
            ("echo $((1+\n", Newline),
            ("echo \"$(echo x)\n", Newline),
            ("{ echo \"$(echo x)\"\n", Semicolon),
            ("echo ${x:-a\n", Newline),
            ("echo a\\\n", Nothing),
            ("echo \"a\\\n", Newline),
            ("echo $(echo \\\n", Newline),
            ("echo ${x:-a\\\n", Nothing),
            ("cat <<E\na\\\n", Nothing),
            ("cat <<E\na\\\nE\n", Newline),
            ("cat <<E\na\\\\\n", Newline),
            ("cat <<'E'\na\\\n", Newline),
            ("{ cat <<-EF\n\\\n\tE\\\nF\n", Blank),
            ("cat <<-EF\nE\\\n\tF\n", Newline),
            ("case a$(b)\\ \"c\" in\n", Blank),
            ("case $(b) in\n", Blank),
            ("{ case a in $(b)) c\n", Semicolon),
            ("for i in 1; do # c\n", Newline),
            ("cat <<E\nx\n", Newline),
            ("{ cat <<-'A B' <<C\n\tA B\nC\n", Blank),
            ("{ echo a >&2\n", Semicolon),
            ("{ : |&\n", Semicolon),
            ("function g {\n", Blank),
            ("coproc {\n", Blank),
            ("coproc NAME {\n", Blank),
        ];
        for (text, between) in cases {
            let mut lines = Lines::default();
            for line in text.split_inclusive('\n') {
                lines.add(line.as_bytes());
            }
            assert_eq!(lines.open().between, between, "{text:?}");
        }
    }

    #[test]
    fn a_command_can_start_some_lines() {
        let cases = [
            ("if true\n", true),
            ("if\n", true),
            ("case a in\n", true),
            ("case a in\na)\n", true),
            ("f() {\n", true),
            ("true &&\n", true),
            ("ls |\\\n", true),
            ("echo \"$(\n", true),
            ("for i in a; do\n", true),
            ("ls \\\n", false),
            ("if true; then ls \\\n", false),
            ("A=1 B='2 3' \\\n", true),
            ("A=1 ls \\\n", false),
            ("A=$(pwd) \\\n", true),
            ("A=\"$(pwd; ls)\" B=(1 2) \\\n", true),
            ("ls $(A=1) \\\n", false),
            ("A+=1 a[1]=2 \\\n", true),
            (">a A=1 2>\"b\"c >&2 \\\n", true),
            ("ls >a \\\n", false),
            ("cat <(ls) \\\n", false),
            ("ls A=1 \\\n", false),
            ("for i in \\\n", false),
            ("echo \"a\n", false),
            ("echo `\n", false),
            ("echo ${x:-\n", false),
            ("x=(\n", false),
            ("[[ a &&\n", false),
            ("cat <<E\n", false),
            ("cat <<E\nE\n", true),
        ];
        for (text, starts) in cases {
            let mut lines = Lines::default();
            for line in text.split_inclusive('\n') {
                lines.add(line.as_bytes());
            }
            assert_eq!(lines.starts_command(), starts, "{text:?}");
        }
    }
}
