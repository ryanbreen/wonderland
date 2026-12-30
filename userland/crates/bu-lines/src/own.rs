//! Commands of the user's own: Vim's reference manual, user-commands.
use super::{seen, Editor, Input, Result, ADDRESS, WRITE};
use std::io::Write;

pub(crate) const NO_CAPITAL: &str = "The name of an own command has no capital";
pub(crate) const KNOWN: &str = "An own command has this name";
pub(crate) const NO_COMMAND: &str = "No such own command";
pub(crate) const AMBIGUOUS: &str = "More than one own command starts so";
pub(crate) const NO_BANG: &str = "No ! allowed";
pub(crate) const BAD_ATTRIBUTE: &str = "This attribute of :command is not here";

/// What the numbers in front of an own command are.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Range {
    None,
    /// Lines: this one if there are none, or all of them.
    Here,
    All,
    /// A number, and what it is if there is none.
    Count(usize),
}

/// What Tab can complete an argument to: Vim's reference manual, :command-completion. Here it
/// is a file for each of them, or nothing.
const COMPLETIONS: [&[u8]; 14] = [
    b"file",
    b"dir",
    b"file_in_path",
    b"buffer",
    b"command",
    b"color",
    b"event",
    b"expression",
    b"filetype",
    b"function",
    b"help",
    b"option",
    b"shellcmd",
    b"var",
];

#[derive(Clone, Debug)]
pub(crate) struct Own {
    name: Vec<u8>,
    /// How many arguments it can have: 0, 1, *, ?, or +.
    takes: u8,
    bang: bool,
    /// Whether another command can come after a bar.
    bar: bool,
    range: Range,
    /// The one file that it is for.
    file: Option<usize>,
    /// What its arguments are, for Tab, and whether that is names of files.
    completes: Vec<u8>,
    files: bool,
    command: Vec<u8>,
    /// The number of the script that made it.
    script: usize,
    /// The file that made it, which can make it again.
    from: Vec<u8>,
}

impl Editor {
    /// :command.
    pub(crate) fn define(&mut self, args: &[u8], bang: bool, out: &mut dyn Write) -> Result<()> {
        let mut own = Own {
            name: Vec::new(),
            takes: b'0',
            bang: false,
            bar: false,
            range: Range::None,
            file: None,
            completes: Vec::new(),
            files: false,
            command: Vec::new(),
            script: self.script,
            from: self
                .sources
                .last()
                .map_or(Vec::new(), |source| source.name.clone()),
        };
        let mut s = args.trim_ascii_start();
        while let Some(rest) = s.strip_prefix(b"-") {
            let end = rest.iter().position(u8::is_ascii_whitespace);
            let (attribute, rest) = rest.split_at(end.unwrap_or(rest.len()));
            s = rest.trim_ascii_start();
            let at = attribute.iter().position(|&b| b == b'=');
            let (key, value) = attribute.split_at(at.unwrap_or(attribute.len()));
            let value = value.strip_prefix(b"=").unwrap_or(value);
            let number = std::str::from_utf8(value).ok().and_then(|n| n.parse().ok());
            match (&key.to_ascii_lowercase()[..], value) {
                (b"nargs", [takes @ (b'0' | b'1' | b'*' | b'?' | b'+')]) => own.takes = *takes,
                (b"bang", b"") => own.bang = true,
                (b"bar", b"") => own.bar = true,
                (b"buffer", b"") => own.file = Some(self.number),
                (b"range", b"") => own.range = Range::Here,
                (b"range", b"%") => own.range = Range::All,
                (b"count", b"") => own.range = Range::Count(0),
                (b"range" | b"count", _) if number.is_some() => {
                    own.range = Range::Count(number.unwrap_or(0));
                }
                (b"complete", value) if COMPLETIONS.contains(&value) => {
                    own.files = matches!(value, b"file" | b"dir" | b"file_in_path");
                    own.completes = value.to_vec();
                }
                _ => return Err(self.blame(attribute, BAD_ATTRIBUTE)),
            }
        }
        let end = s.iter().position(|b| !b.is_ascii_alphanumeric());
        let (name, rest) = s.split_at(end.unwrap_or(s.len()));
        let command = rest.trim_ascii_start();
        if command.is_empty() {
            return self.list_own(name, out);
        }
        if !name.first().is_some_and(u8::is_ascii_uppercase) {
            return Err(NO_CAPITAL);
        }
        if !rest.starts_with(b" ") && !rest.starts_with(b"\t") {
            return Err("Invalid argument");
        }
        let same = |old: &Own| old.name == name && old.file == own.file;
        if let Some(at) = self.own.iter().position(same) {
            if !bang && (own.from.is_empty() || self.own[at].from != own.from) {
                return Err(self.blame(name, KNOWN));
            }
            self.own.remove(at);
        }
        (own.name, own.command) = (name.to_vec(), command.to_vec());
        self.own.push(own);
        self.own.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(())
    }
    fn list_own(&mut self, start: &[u8], out: &mut dyn Write) -> Result<()> {
        self.table = true;
        let listed = |own: &&Own| {
            own.name.starts_with(start) && own.file.is_none_or(|file| file == self.number)
        };
        let mut listed = self.own.iter().filter(listed).peekable();
        if listed.peek().is_none() {
            self.table = false;
            return writeln!(out, "No user-defined commands found").map_err(|_| WRITE);
        }
        let mut text = b"    Name              Args Address Complete    Definition\n".to_vec();
        for own in listed {
            let flags = [
                (own.bang, b'!'),
                (false, b'"'),
                (own.file.is_some(), b'b'),
                (own.bar, b'|'),
            ];
            text.extend(flags.map(|(on, flag)| if on { flag } else { b' ' }));
            let name = String::from_utf8_lossy(&own.name);
            let range = match own.range {
                Range::None => String::new(),
                Range::Here => ".".to_owned(),
                Range::All => "%".to_owned(),
                Range::Count(n) => format!("{n}c"),
            };
            let takes = char::from(own.takes);
            let files = String::from_utf8_lossy(&own.completes);
            text.extend(format!("{name:<17} {takes}    {range:<7} {files:<11} ").bytes());
            text.extend([&own.command[..], b"\n"].concat());
        }
        out.write_all(&seen(&text)).map_err(|_| WRITE)
    }
    /// :delcommand and :comclear.
    pub(crate) fn undefine(&mut self, name: Option<&[u8]>) -> Result<()> {
        let count = self.own.len();
        match name {
            None => self.own.clear(),
            Some(name) => {
                self.own.retain(|own| own.name != name);
                if self.own.len() == count {
                    return Err(self.blame(name, NO_COMMAND));
                }
            }
        }
        Ok(())
    }

    /// The names of the own commands, for Tab.
    pub(crate) fn own_names(&self) -> impl Iterator<Item = &[u8]> {
        self.own.iter().map(|own| &own.name[..])
    }
    /// Whether the arguments of an own command are names of files.
    pub(crate) fn own_takes_files(&self, name: &[u8]) -> bool {
        matches!(self.own_command(name), Some(Ok(own)) if own.files)
    }
    /// How much of an own command's name this is, as exists() tells it.
    pub(crate) fn has_command(&self, name: &[u8]) -> usize {
        match self.own_command(name) {
            None => 0,
            Some(Ok(own)) => 1 + usize::from(own.name == name),
            Some(Err(_)) => 3,
        }
    }
    /// The own command that a name, or its start, stands for.
    fn own_command(&self, name: &[u8]) -> Option<Result<&Own>> {
        if !name.first().is_some_and(u8::is_ascii_uppercase) {
            return None;
        }
        let here = |own: &&Own| own.file.is_none_or(|file| file == self.number);
        let mut all: Vec<_> = self.own.iter().filter(here).collect();
        // One for this file comes before one for all.
        all.sort_by_key(|own| own.file.is_none());
        if let Some(own) = all.iter().find(|own| own.name == name) {
            return Some(Ok(own));
        }
        let mut starts = all.into_iter().filter(|own| own.name.starts_with(name));
        let first = starts.next()?;
        Some(match starts.any(|own| own.name != first.name) {
            true => Err(AMBIGUOUS),
            false => Ok(first),
        })
    }

    /// Whether a bar ends the arguments of the own command at the start of a line, and those
    /// arguments.
    pub(crate) fn own_bar<'a>(&self, line: &'a [u8]) -> Option<(bool, &'a [u8])> {
        let end = line.iter().take_while(|b| b.is_ascii_alphanumeric());
        let (name, rest) = line.split_at(end.count());
        match self.own_command(name)? {
            Ok(own) => Some((own.bar, rest)),
            Err(_) => None,
        }
    }

    /// Run an own command, if the line has one.
    pub(crate) fn run_own<'a>(
        &mut self,
        line: &'a [u8],
        (range, named): (Option<(usize, usize)>, Option<(usize, usize)>),
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Option<Result<()>> {
        let end = line
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        let (name, rest) = line.split_at(end);
        let own = match self.own_command(name)? {
            Ok(own) => own.clone(),
            Err(error) => return Some(Err(error)),
        };
        let bang = rest.starts_with(b"!");
        let end = super::ends::of_own(self, &rest[usize::from(bang)..], own.bar);
        *next = end.next;
        let plain = end.plain();
        let args = super::commands::trimmed(plain.as_deref().unwrap_or(end.args));
        // A number that is no line stays as it is, also at a closed fold.
        let range = if matches!(own.range, Range::Count(_)) { named } else { range };
        let result = self.own_line(&own, bang, range, args);
        Some(result.and_then(|line| {
            let script = std::mem::replace(&mut self.script, own.script);
            let result = self.apart(|editor| editor.execute(&line, input, out));
            self.script = script;
            result
        }))
    }
    /// The command line that an own command stands for.
    fn own_line(
        &mut self,
        own: &Own,
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
    ) -> Result<Vec<u8>> {
        if bang && !own.bang {
            return Err(NO_BANG);
        }
        if range.is_some() && own.range == Range::None {
            return Err(super::more::NO_RANGE);
        }
        match own.takes {
            b'0' if !args.is_empty() => return Err(self.blame(args, "Trailing characters")),
            b'1' | b'+' if args.is_empty() => return Err("Argument required"),
            _ => {}
        }
        let mut args = args;
        let last = self.buffer.len();
        let (low, high) = match own.range {
            Range::Count(usual) => {
                let given = super::address::number(&mut args)?;
                args = args.trim_ascii_start();
                let count = given.or(range.map(|range| range.1)).unwrap_or(usual);
                (count, count)
            }
            Range::All => range.unwrap_or((1.min(last), last)),
            // A text without lines has no current one.
            _ => range.unwrap_or((self.buffer.dot.min(last), self.buffer.dot.min(last))),
        };
        if high > last && !matches!(own.range, Range::Count(_)) {
            return Err(ADDRESS);
        }
        let quoted = |text: &[u8]| {
            let mut all = b"\"".to_vec();
            for &b in text {
                if matches!(b, b'"' | b'\\') {
                    all.push(b'\\');
                }
                all.push(b);
            }
            all.push(b'"');
            all
        };
        let count = match own.range {
            Range::Count(_) => low.to_string(),
            _ => range.map_or(-1, |range| range.1 as i64).to_string(),
        };
        let mut line = Vec::new();
        let mut rest = &own.command[..];
        while let Some((&b, tail)) = rest.split_first() {
            let end = tail.iter().position(|&b| b == b'>').filter(|_| b == b'<');
            let new = end.and_then(|end| {
                Some(match &tail[..end] {
                    b"args" => args.to_vec(),
                    b"q-args" => quoted(args),
                    b"f-args" => {
                        let words = words_of(args);
                        let words = words.iter().map(|word| quoted(word));
                        words.collect::<Vec<_>>().join(&b", "[..])
                    }
                    b"bang" => if bang { &b"!"[..] } else { b"" }.to_vec(),
                    b"line1" => low.to_string().into_bytes(),
                    b"line2" => high.to_string().into_bytes(),
                    b"count" => count.clone().into_bytes(),
                    b"range" => {
                        let ends = range.map_or(0, |(low, high)| 1 + u8::from(low != high));
                        vec![b'0' + ends]
                    }
                    b"mods" | b"reg" | b"register" => Vec::new(),
                    b"q-mods" | b"q-reg" | b"q-register" | b"q-bang" => match &tail[..end] {
                        b"q-bang" if bang => b"\"!\"".to_vec(),
                        _ => b"\"\"".to_vec(),
                    },
                    b"lt" => b"<".to_vec(),
                    _ => return None,
                })
            });
            match (new, end) {
                (Some(new), Some(end)) => {
                    line.extend(new);
                    rest = &tail[end + 1..];
                }
                _ => {
                    line.push(b);
                    rest = tail;
                }
            }
        }
        Ok(line)
    }
}

/// The words that <f-args> gives. Vim's reference manual, <f-args>: a backslash is in front of a
/// blank or a backslash that a word holds.
fn words_of(args: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut rest = args;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        match (b, tail.split_first()) {
            (b'\\', Some((&next, after))) if b"\\ \t".contains(&next) => {
                word.get_or_insert_default().push(next);
                rest = after;
            }
            (b' ' | b'\t', _) => words.extend(word.take()),
            _ => word.get_or_insert_default().push(b),
        }
    }
    words.extend(word);
    words
}
