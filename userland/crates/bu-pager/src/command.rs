//! less(1) !, #, |, and v: a command with the names of files in it. Somebody else
//! can have chosen a name, so nothing in it may count as a part of the command. A
//! name with a character that a shell could act on goes along in a variable of the
//! environment, and the command has that variable, in quotes, in its place.
use super::names;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

/// What a form is made of once its letters are filled in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Text(Vec<u8>),
    /// A file, and whether its name is quoted wherever it stands, as with %g.
    Name(Vec<u8>, bool),
    /// The address of a link, or a part of one, which is no file.
    Word(Vec<u8>),
}

/// The parts as less shows them, or reads them itself.
pub fn text(parts: &[Part]) -> Vec<u8> {
    let bytes = parts.iter().map(|part| match part {
        Part::Text(text) | Part::Name(text, false) | Part::Word(text) => text.clone(),
        Part::Name(name, true) => names::quoted(name),
    });
    bytes.collect::<Vec<_>>().concat()
}

/// A line with the file in the place of `%`, and the one before in the place of
/// `#`, which stays if there is none. Two of them stand for one.
pub fn parts(line: &[u8], file: &OsStr, previous: Option<&OsStr>, quoted: bool) -> Vec<Part> {
    let mut out = Vec::new();
    let mut plain = Vec::new();
    let mut rest = line;
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        let name = match c {
            b'%' | b'#' if tail.first() == Some(&c) => {
                rest = &tail[1..];
                None
            }
            b'%' => Some(file),
            b'#' => previous,
            _ => None,
        };
        if let Some(name) = name {
            out.push(Part::Text(std::mem::take(&mut plain)));
            out.push(Part::Name(name.as_bytes().to_vec(), quoted));
        } else {
            plain.push(c);
        }
    }
    out.push(Part::Text(plain));
    out
}

/// The line that a handler wrote for a link, with what it took from the form apart
/// from its own text. The next shell must not read an address either, also where the
/// handler wrote only a part of it.
pub fn answer(line: &[u8], form: &[Part]) -> Vec<Part> {
    let mut out = Vec::new();
    let mut own = Vec::new();
    let mut rest = line;
    // Behind a piece of an address, a single character can be the rest of it.
    let mut least = 2;
    while let Some((&c, tail)) = rest.split_first() {
        let pieces = form.iter().filter_map(|part| match part {
            Part::Word(word) => {
                let n = shared(rest, word);
                // A blank before a piece is the handler's own.
                let taken = n >= least && !names::is_plain(&rest[..n]) && (c != b' ' || least == 1);
                taken.then(|| (n, Part::Word(rest[..n].to_vec())))
            }
            Part::Name(name, _) if !names::is_plain(name) && rest.starts_with(name) => {
                (!name.is_empty()).then(|| (name.len(), Part::Name(name.clone(), false)))
            }
            _ => None,
        });
        if let Some((n, piece)) = pieces.max_by_key(|piece| piece.0) {
            out.push(Part::Text(std::mem::take(&mut own)));
            out.push(piece);
            rest = &rest[n..];
            least = 1;
        } else {
            own.push(c);
            rest = tail;
            least = 2;
        }
    }
    out.push(Part::Text(own));
    out
}

/// The length of the longest start of `text` that is anywhere in `word`.
fn shared(text: &[u8], word: &[u8]) -> usize {
    let same = |at: usize| {
        let both = text.iter().zip(&word[at..]);
        both.take_while(|(a, b)| a == b).count()
    };
    (0..word.len()).map(same).max().unwrap_or(0)
}

/// The quotes, and the commands inside a command, that are open.
#[derive(Default)]
struct Open {
    stack: Vec<u8>,
    escaped: bool,
    last: u8,
}
impl Open {
    fn take_up(&mut self, c: u8) {
        let top = self.stack.last().copied();
        let before = std::mem::replace(&mut self.last, c);
        if std::mem::take(&mut self.escaped) {
            return;
        }
        match (c, top) {
            (b'\'', Some(b'\'')) | (b'"', Some(b'"')) | (b')', Some(b'(')) | (b'`', Some(b'`')) => {
                self.stack.pop();
            }
            (_, Some(b'\'')) | (b'\'', Some(b'"')) => (),
            (b'\\', _) => self.escaped = true,
            (b'\'' | b'"' | b'`', _) => self.stack.push(c),
            (b'(', top) if before == b'$' || top == Some(b'(') => self.stack.push(c),
            _ => (),
        }
    }
    /// The quote that the next character is inside of.
    fn quote(&self) -> Option<u8> {
        let top = self.stack.last().copied();
        top.filter(|c| matches!(c, b'\'' | b'"'))
    }
}

/// A line for the shell.
#[derive(Clone, Default)]
pub struct Command {
    /// What the shell gets.
    pub line: Vec<u8>,
    /// The same with the names in it, for someone to read.
    pub shown: Vec<u8>,
    /// The variables that the line has for names.
    pub variables: Vec<(String, OsString)>,
}
impl Command {
    pub fn new(parts: &[Part]) -> Self {
        let mut to = Self::default();
        let mut open = Open::default();
        for part in parts {
            match part {
                Part::Text(text) => {
                    text.iter().for_each(|&c| open.take_up(c));
                    to.line.extend(text);
                    to.shown.extend(text);
                }
                Part::Name(name, quoted) => {
                    // Only at the start of a word can a name look like an option.
                    let before = to.line.iter().rfind(|c| !b"'\"".contains(c));
                    let starts =
                        before.is_none_or(|c| c.is_ascii_whitespace() || b";|&()<>=`{".contains(c));
                    let name = if starts {
                        names::argument(name)
                    } else {
                        name.clone()
                    };
                    to.name(name, *quoted, open.quote())
                }
                Part::Word(word) => to.name(word.clone(), false, open.quote()),
            }
        }
        to
    }

    /// Put a name where the quote is open, as text that no shell reads.
    fn name(&mut self, name: Vec<u8>, quoted: bool, quote: Option<u8>) {
        self.shown.extend(names::quoted(&name));
        if names::is_plain(&name) {
            self.line.extend(name);
            return;
        }
        let variable = format!("less_name_{}", self.variables.len() + 1);
        // The quote ends before the variable, and starts again behind it.
        self.line.extend(quote);
        self.line.extend(format!("\"${variable}\"").bytes());
        self.line.extend(quote);
        // %g inside of quotes is for another shell.
        let value = if quoted && quote.is_some() {
            names::quoted_in_line(&name)
        } else {
            name
        };
        self.variables.push((variable, names::os(value)));
    }

    /// Take the hyphen away that keeps a command off the terminal.
    pub fn is_silent(&mut self) -> bool {
        let silent = self.line.starts_with(b"-");
        if silent {
            self.line.remove(0);
            self.shown.remove(0);
        }
        silent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_a_line() {
        let file = OsStr::new("a b");
        let read = |line: &str, before| text(&parts(line.as_bytes(), file, before, true));
        assert_eq!(read("wc % #", Some(OsStr::new("c"))), b"wc a\\ b c");
        assert_eq!(read("date +%%d ##", None), b"date +%d #");
        assert_eq!(read("ls #", None), b"ls #");
    }

    /// What the words of a line are once a shell has read it.
    fn words(form: &[Part]) -> String {
        let command = Command::new(form);
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(names::os(
                [b"printf '[%s]' ", command.line.as_slice()].concat(),
            ))
            .envs(command.variables)
            .output()
            .unwrap();
        assert!(out.stderr.is_empty(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn a_name_is_never_a_part_of_the_command() {
        let name = |name: &str, quoted| Part::Name(name.into(), quoted);
        let part = |text: &str| Part::Text(text.into());
        for file in [
            "a;echo x|sh",
            "$(echo x)",
            "`echo x`",
            "a\necho x\n",
            "it's",
            "a \" b",
            "'\necho x\n'",
            "*",
            "back\\",
        ] {
            for (before, after) in [
                ("", ""),
                ("\"", "\""),
                ("'", "'"),
                ("\"$(printf %s \"", "\")\""),
                ("\"`printf %s \"", "\"`\""),
            ] {
                let seen = words(&[part(before), name(file, false), part(after)]);
                // The shell takes the last line breaks off what a command wrote.
                let inner = before.len() > 1;
                let whole = if inner { file.trim_end() } else { file };
                assert_eq!(seen, format!("[{whole}]"), "{before}");
            }
            let command = Command::new(&[part("sh -c 'printf %s "), name(file, true), part("'")]);
            assert!(!command.line.windows(4).any(|part| part == b"echo"));
        }
        assert_eq!(words(&[part("'"), name("a;b", true), part("'")]), "[a\\;b]");
    }

    /// What a handler writes goes to a second shell.
    #[test]
    fn an_address_is_never_a_part_of_a_command() {
        for uri in [
            "https://x/$(echo x)`echo x`;echo x|cat&",
            "h:a b&c=d?*[x]",
            "h$(echo x)",
        ] {
            let run = |command: Command| {
                let shell = std::process::Command::new("/bin/sh")
                    .arg("-c")
                    .arg(names::os(command.line))
                    .envs(command.variables)
                    .output()
                    .unwrap();
                assert!(shell.stderr.is_empty(), "{shell:?}");
                shell.stdout
            };
            let form = |before: &str, after: &str| {
                let text = |text: &str| Part::Text(text.into());
                [text(before), Part::Word(uri.into()), text(after)]
            };
            for (before, after) in [
                ("printf '%s ' \"printf '[%s]'\" ", ""),
                ("printf '%s\\n' \"printf '[%s]' '", "'\""),
                ("printf '%s\\n' 'printf \"[%s]\" \"", "\"'"),
            ] {
                let form = form(before, after);
                let line: Vec<u8> = run(Command::new(&form));
                let line = line.trim_ascii_end().to_vec();
                let seen = run(Command::new(&answer(&line, &form)));
                assert_eq!(seen, format!("[{uri}]").as_bytes(), "{before}");
            }
            // A handler that takes the scheme off.
            let changed = [b"printf '[%s]' x", &uri.as_bytes()[1..]].concat();
            let seen = run(Command::new(&answer(&changed, &form("", ""))));
            assert_eq!(seen, format!("[x{}]", &uri[1..]).as_bytes());
        }
    }

    #[test]
    fn a_name_is_no_option() {
        let line = |before: &str, name: &str| {
            let form = [Part::Text(before.into()), Part::Name(name.into(), true)];
            String::from_utf8(Command::new(&form).line).unwrap()
        };
        assert_eq!(line("vi +1 ", "+x"), "vi +1 ./+x");
        assert_eq!(line("rm \"", "-rf"), "rm \"./-rf");
        assert_eq!(line("cp a backup", "-x"), "cp a backup-x");
        assert_eq!(line("cat ", "-"), "cat -");
        assert_eq!(line("cat ", "/tmp/-x"), "cat /tmp/-x");
    }
}
