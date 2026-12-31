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

/// How much of a line a value takes that stands at its start, as it is or, without quotes,
/// with a backslash before some of its characters.
fn standing(line: &[u8], value: &[u8], quoted: bool) -> Option<usize> {
    if line.starts_with(value) {
        return Some(value.len());
    }
    let mut at = 0;
    for c in value {
        if !quoted && line.get(at) == Some(&b'\\') {
            at += 1;
        }
        if line.get(at) != Some(c) {
            return None;
        }
        at += 1;
    }
    Some(at)
}

/// The line that a handler wrote for a link. Where a whole address or name of the form
/// stands in it, that is apart from the handler's own text, so that the next shell reads
/// no command in it. Everything else stays as the handler wrote it, and what the handler
/// quoted itself is right. There is no line if a character without quotes could be of a
/// command, and is one of an address that does not stand in the line as a whole: the
/// handler can have taken it from there. Two characters that stand side by side in both are
/// always taken for a part of the address.
pub fn answer(line: &[u8], form: &[Part]) -> Option<Vec<Part>> {
    let values = form.iter().filter_map(|part| match part {
        Part::Word(value) | Part::Name(value, _) => Some((value.as_slice(), part)),
        Part::Text(_) => None,
    });
    let values: Vec<_> = values
        .filter(|(value, _)| !value.is_empty() && !names::is_plain(value))
        .collect();
    let has = |pair: [u8; 2]| {
        let mut all = values.iter().flat_map(|(value, _)| value.windows(2));
        all.any(|two| two == pair)
    };
    let mut out = Vec::new();
    let mut own = Vec::new();
    // The values that stand in the line, and the handler's characters that act on a shell.
    let mut stand = vec![false; values.len()];
    let mut acting = Vec::new();
    let mut open = Open::default();
    let mut rest = line;
    while let Some((&c, tail)) = rest.split_first() {
        let quoted = open.quote().is_some();
        let whole = values.iter().enumerate().filter(|_| !open.escaped);
        let whole = whole
            .filter_map(|(i, (value, part))| Some((standing(rest, value, quoted)?, i, part)))
            .max_by_key(|(length, ..)| *length);
        if let Some((length, i, part)) = whole {
            stand[i] = true;
            out.push(Part::Text(std::mem::take(&mut own)));
            out.push(match part {
                Part::Name(name, _) => Part::Name(name.clone(), false),
                part => (*part).clone(),
            });
            rest = &rest[length..];
            continue;
        }
        let before = own.last().is_some_and(|&b| has([b, c]));
        if open.acts(c) && (before || tail.first().is_some_and(|&a| has([c, a]))) {
            return None;
        }
        // Between two words, a blank does no harm.
        if open.acts(c) && !b" \t".contains(&c) {
            acting.push(c);
        }
        open.take_up(c);
        own.push(c);
        rest = tail;
    }
    let mut absent = values.iter().zip(stand).filter(|(_, stands)| !stands);
    if absent.any(|((value, _), _)| value.iter().any(|c| acting.contains(c))) {
        return None;
    }
    out.push(Part::Text(own));
    Some(out)
}

/// The quotes, and the commands inside a command, that are open.
#[derive(Default)]
pub(crate) struct Open {
    stack: Vec<u8>,
    escaped: bool,
    last: u8,
}
impl Open {
    pub fn take_up(&mut self, c: u8) {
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
    pub fn quote(&self) -> Option<u8> {
        let top = self.stack.last().copied();
        top.filter(|c| matches!(c, b'\'' | b'"'))
    }

    /// Whether the next character would end a word or a command, or start one.
    fn acts(&self, c: u8) -> bool {
        // As in 2>&1, which names a file.
        let names_file = c == b'&' && matches!(self.last, b'<' | b'>');
        match self.quote() {
            _ if self.escaped || names_file => false,
            Some(b'\'') => false,
            Some(_) => b"$`".contains(&c),
            None => b"$`&;|<>()\n\t ".contains(&c),
        }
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
            "https://x/a?b=1&1=2&c;d",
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
                let seen = run(Command::new(&answer(&line, &form).unwrap()));
                assert_eq!(seen, format!("[{uri}]").as_bytes(), "{before}");
            }
            // As the handler writes it: in quotes, without any, or as printf %q does.
            let own = String::from_utf8(names::quoted(uri.as_bytes())).unwrap();
            let form = form("", "");
            for word in [
                format!("'{uri}'"),
                format!("\"{uri}\""),
                uri.into(),
                own.clone(),
            ] {
                for tail in ["", " 2>&1", "&", ";", " >&1 2>&1 &"] {
                    let line = format!("printf '[%s]' {word}{tail}");
                    let seen = run(Command::new(&answer(line.as_bytes(), &form).unwrap()));
                    assert_eq!(seen, format!("[{uri}]").as_bytes(), "{line}");
                }
            }
            // A handler that takes the scheme off has to quote what is left.
            let part = &uri[1..];
            let answer = |line: String| answer(line.as_bytes(), &form);
            assert_eq!(answer(format!("printf '[%s]' y{part}")), None);
            for word in [format!("'y{part}'"), format!("y{}", &own[1..])] {
                let seen = run(Command::new(
                    &answer(format!("printf '[%s]' {word}")).unwrap(),
                ));
                assert_eq!(seen, format!("[y{part}]").as_bytes());
            }
        }
    }

    /// What a handler takes from an address can be a single character, or stand beside others
    /// than there.
    #[test]
    fn a_character_of_an_address_is_no_command() {
        let asked =
            |uri: &str, line: &str| answer(line.as_bytes(), &[Part::Word(uri.into())]).is_some();
        for c in [";", "|", "&", "`", "$", "(", ")", "<", ">", "\n"] {
            let uri = format!("telnet://{c}:reboot");
            for line in ["telnet {} reboot", "echo y{} id", "telnet reboot {}"] {
                assert!(!asked(&uri, &line.replace("{}", c)), "{c} {line}");
            }
            // In quotes, it is a word.
            assert!(asked(&uri, &format!("telnet '{c}' 'reboot'")), "{c}");
        }
        for line in ["echo y; id", "echo y 2>&1; id"] {
            assert!(!asked("foo:x;id", line), "{line}");
        }
        // The handler's own characters stay, with the whole address and with a harmless part.
        for line in [
            "a 'h:x;y' 2>&1 | b &",
            "a h:x\\;y 2>&1 | b &",
            "a x 2>&1 | b &",
        ] {
            assert!(asked("h:x;y", line), "{line}");
        }
        assert!(!asked("telnet://;:reboot", "telnet \"$(cat ;)\" reboot"));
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
