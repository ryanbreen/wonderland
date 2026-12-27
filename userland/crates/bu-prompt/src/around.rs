//! The command around the cursor in a line of a shell, and the words of that command.
use crate::{
    expansion::{after_braces, after_quoted},
    words::is_assignment,
};
use std::ops::Range;

/// The reserved words that a command can follow.
const PREFIXES: [&[u8]; 11] = [
    b"if", b"then", b"else", b"elif", b"while", b"until", b"do", b"{", b"!", b"time", b"coproc",
];

/// The simple command around the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct Around {
    /// Where its name is. It is empty where one can start.
    pub name: Range<usize>,
    pub end: usize,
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
    pub fn find(line: &[u8], point: usize) -> Option<Self> {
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
    pub fn is_initial(&self, point: usize) -> bool {
        point <= self.name.end
    }
}

/// The words of a command as `COMP_WORDS` has them. A run of the characters
/// that end a word is a word itself.
pub fn split(line: &[u8], breaks: &[u8]) -> Vec<Range<usize>> {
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

#[cfg(test)]
mod tests {
    use super::{split, Around};
    use crate::words::BREAKS;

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
