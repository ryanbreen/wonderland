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
}

/// The parts as less shows them, or reads them itself.
pub fn text(parts: &[Part]) -> Vec<u8> {
    let bytes = parts.iter().map(|part| match part {
        Part::Text(text) | Part::Name(text, false) => text.clone(),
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
                Part::Name(name, quoted) => to.name(name, *quoted, open.quote()),
            }
        }
        to
    }

    fn name(&mut self, name: &[u8], quoted: bool, quote: Option<u8>) {
        // Only at the start of a word can a name look like an option.
        let before = self.line.iter().rfind(|c| !b"'\"".contains(c));
        let starts = before.is_none_or(|c| c.is_ascii_whitespace() || b";|&()<>=`{".contains(c));
        let name = if starts {
            names::argument(name)
        } else {
            name.to_vec()
        };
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
