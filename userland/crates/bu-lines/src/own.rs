//! Commands of the user's own: Vim's reference manual, user-commands.
use super::{seen, Editor, Input, Result, ADDRESS, WRITE};
use std::io::Write;

pub(crate) const NO_CAPITAL: &str = "The name of an own command has no capital";
pub(crate) const KNOWN: &str = "E174: Command already exists: add ! to replace it:";
pub(crate) const NO_COMMAND: &str = "No such own command";
pub(crate) const AMBIGUOUS: &str = "More than one own command starts so";
pub(crate) const NO_BANG: &str = "No ! allowed";
const BAD_ATTRIBUTE: &str = "E181: Invalid attribute:";
const NO_ATTRIBUTE: &str = "E175: No attribute specified";
const BAD_ARGUMENTS: &str = "E176: Invalid number of arguments";
const TWO_COUNTS: &str = "E177: Count cannot be specified twice";
const BAD_COUNT: &str = "E178: Invalid default value for count";
const NEEDS_COMPLETE: &str = "E179: Argument required for -complete";
const NEEDS_ADDRESS: &str = "E179: Argument required for -addr";
const BAD_COMPLETE: &str = "E180: Invalid complete value:";
const BAD_ADDRESS: &str = "E180: Invalid address type value:";
const BAD_NAME: &str = "E182: Invalid command name";
const RESERVED: &str = "E841: Reserved name, cannot be used for user defined command";
const NO_FUNCTION: &str = "E467: Custom completion requires a function argument";
const NO_ARGUMENT: &str = "E468: Completion argument only allowed for custom completion";
const NOTHING_TO_COMPLETE: &str = "E1208: -complete used without allowing arguments";
const NOT_HERE: &str = "E1237: No such user-defined command in current buffer:";
const BAD_REGISTER: &str = "E850: Invalid register name:";

/// What the numbers in front of an own command are.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Range {
    None,
    /// This one if there are none, or all of them.
    Here,
    All,
    /// A number in front, and what it is if there is none.
    Number(i64),
    /// The same for a number that can also come first after the command.
    Count(i64),
}

/// The attribute -addr: what the numbers count, and how a list says that.
const ADDRESSES: [(&str, &str); 8] = [
    ("lines", ""),
    ("arguments", "arg"),
    ("buffers", "buf"),
    ("loaded_buffers", "load"),
    ("windows", "win"),
    ("tabs", "tab"),
    ("quickfix", "qf"),
    ("other", "?"),
];

/// What Tab can complete an argument to: Vim's reference manual, :command-completion. Those that
/// have nothing to offer here are taken.
const COMPLETIONS: [&[u8]; 43] = [
    b"arglist",
    b"augroup",
    b"behave",
    b"breakpoint",
    b"buffer",
    b"color",
    b"command",
    b"compiler",
    b"cscope",
    b"custom",
    b"customlist",
    b"diff_buffer",
    b"dir",
    b"dir_in_path",
    b"environment",
    b"event",
    b"expression",
    b"file",
    b"file_in_path",
    b"filetype",
    b"function",
    b"help",
    b"highlight",
    b"history",
    b"keymap",
    b"locale",
    b"mapclear",
    b"mapping",
    b"menu",
    b"messages",
    b"option",
    b"packadd",
    b"runtime",
    b"scriptnames",
    b"shellcmd",
    b"shellcmdline",
    b"sign",
    b"syntax",
    b"syntime",
    b"tag",
    b"tag_listfiles",
    b"user",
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
    /// Whether its first argument can be the name of a register.
    register: bool,
    range: Range,
    /// The place in ADDRESSES.
    address: usize,
    /// The one file that it is for.
    file: Option<usize>,
    /// What its arguments are, for Tab, and the function that knows them.
    completes: Vec<u8>,
    function: Vec<u8>,
    command: Vec<u8>,
    /// The number of the script that made it, or none if it runs as one of those that use it.
    script: Option<usize>,
    /// The file that made it, which can make it again.
    from: Vec<u8>,
    /// Which reading of that file it was.
    reading: usize,
}

impl Editor {
    /// :command.
    pub(crate) fn define(&mut self, args: &[u8], bang: bool, out: &mut dyn Write) -> Result<()> {
        let from = self.sources.last();
        let mut own = Own {
            name: Vec::new(),
            takes: b'0',
            bang: false,
            bar: false,
            register: false,
            range: Range::None,
            address: 0,
            file: None,
            completes: Vec::new(),
            function: Vec::new(),
            command: Vec::new(),
            script: Some(self.script),
            from: from.map_or(Vec::new(), |source| source.name.to_vec()),
            reading: self.reading,
        };
        let mut s = args.trim_ascii_start();
        let mut any = false;
        while let Some(rest) = s.strip_prefix(b"-") {
            any = true;
            let end = rest.iter().position(u8::is_ascii_whitespace);
            let (attribute, after) = rest.split_at(end.unwrap_or(rest.len()));
            if attribute.is_empty() {
                return Err(NO_ATTRIBUTE);
            }
            self.attribute(&mut own, attribute, rest)?;
            s = after.trim_ascii_start();
        }
        let end = s.iter().position(|b| !b.is_ascii_alphanumeric());
        let (name, rest) = s.split_at(end.unwrap_or(s.len()));
        let command = rest.trim_ascii_start();
        if command.is_empty() && !any {
            return self.list_own(name, out);
        }
        if !matches!(rest, [] | [b' ' | b'\t', ..]) {
            return Err(BAD_NAME);
        }
        if !name.first().is_some_and(u8::is_ascii_uppercase) {
            return Err(NO_CAPITAL);
        }
        if name == b"X" || b"Next".starts_with(name) {
            return Err(RESERVED);
        }
        if !own.completes.is_empty() && own.takes == b'0' {
            return Err(NOTHING_TO_COMPLETE);
        }
        let same = |old: &Own| old.name == name && old.file == own.file;
        if let Some(at) = self.own.iter().position(same) {
            // A file that is read again makes its commands again.
            let old = &self.own[at];
            let again = old.from == own.from && old.reading != own.reading;
            if !bang && (own.from.is_empty() || !again) {
                return Err(self.blame(s, KNOWN));
            }
            self.own.remove(at);
        }
        (own.name, own.command) = (name.to_vec(), command.to_vec());
        self.own.push(own);
        self.own.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(())
    }
    /// One attribute of :command, and all that comes from it on. A name can be cut off.
    fn attribute(&mut self, own: &mut Own, attribute: &[u8], rest: &[u8]) -> Result<()> {
        const NAMES: [&str; 5] = ["bang", "buffer", "register", "keepscript", "bar"];
        const VALUED: [&str; 5] = ["nargs", "range", "count", "complete", "addr"];
        let word = attribute.to_ascii_lowercase();
        let is_start = |name: &&&str| name.as_bytes().starts_with(&word);
        match NAMES.iter().find(is_start) {
            Some(&"bang") => own.bang = true,
            Some(&"buffer") => own.file = Some(self.number),
            Some(&"register") => own.register = true,
            Some(&"keepscript") => own.script = None,
            Some(_) => own.bar = true,
            None => {
                let at = attribute.iter().position(|&b| b == b'=');
                let (key, value) = attribute.split_at(at.unwrap_or(attribute.len()));
                let value = value.strip_prefix(b"=");
                let key = key.to_ascii_lowercase();
                let is_start = |name: &&&str| name.as_bytes().starts_with(&key);
                let after = &rest[(key.len() + 1).min(rest.len())..];
                match VALUED.iter().find(is_start) {
                    Some(&"nargs") => match value {
                        Some([takes @ (b'0' | b'1' | b'*' | b'?' | b'+')]) => own.takes = *takes,
                        _ => return Err(BAD_ARGUMENTS),
                    },
                    Some(&"range") => {
                        own.range = match value {
                            None => match own.range {
                                Range::Count(n) => Range::Count(n),
                                _ => Range::Here,
                            },
                            Some(b"%") => Range::All,
                            Some(n) => Range::Number(count(own.range, n)?),
                        }
                    }
                    Some(&"count") => {
                        if own.range == Range::None && own.address == 0 {
                            own.address = ADDRESSES.len() - 1;
                        }
                        own.range = match (value, own.range) {
                            (None, Range::Number(n) | Range::Count(n)) => Range::Count(n),
                            (None, _) => Range::Count(0),
                            (Some(n), _) => Range::Count(count(own.range, n)?),
                        }
                    }
                    Some(&"complete") => {
                        let value = value.ok_or(NEEDS_COMPLETE)?;
                        let comma = value.iter().position(|&b| b == b',');
                        let (kind, function) = value.split_at(comma.unwrap_or(value.len()));
                        if !COMPLETIONS.contains(&kind) {
                            return Err(self.blame(after, BAD_COMPLETE));
                        }
                        let custom = kind.starts_with(b"custom");
                        match (custom, function) {
                            (false, []) => {}
                            (false, _) => return Err(NO_ARGUMENT),
                            (true, [] | [_]) => return Err(NO_FUNCTION),
                            (true, [_, name @ ..]) => own.function = self.function_name(name),
                        }
                        own.completes = kind.to_vec();
                    }
                    Some(_) => {
                        let value = value.ok_or(NEEDS_ADDRESS)?;
                        let same = |(name, _): &(&str, &str)| name.as_bytes() == value;
                        let Some(at) = ADDRESSES.iter().position(same) else {
                            return Err(self.blame(value, BAD_ADDRESS));
                        };
                        own.address = at;
                        if own.range == Range::None {
                            own.range = Range::Here;
                        }
                    }
                    None => return Err(self.blame(attribute, BAD_ATTRIBUTE)),
                }
            }
        }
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
                (own.register, b'"'),
                (own.file.is_some(), b'b'),
                (own.bar, b'|'),
            ];
            let mut flags: Vec<_> = flags
                .iter()
                .filter(|flag| flag.0)
                .map(|flag| flag.1)
                .collect();
            flags.resize(4, b' ');
            text.extend(flags);
            let name = String::from_utf8_lossy(&own.name);
            let range = match own.range {
                Range::None => String::new(),
                Range::Here => ".".to_owned(),
                Range::All => "%".to_owned(),
                Range::Number(n) => n.to_string(),
                Range::Count(n) => format!("{n}c"),
            };
            let range = format!("{range:<2} {}", ADDRESSES[own.address].1);
            let takes = char::from(own.takes);
            let kind = String::from_utf8_lossy(&own.completes);
            let mut line = format!("{name:<17} {takes}    {range:<7} ");
            // A long name takes the room that is left for the next columns.
            while line.len() > 31 && line.contains("     ") {
                line = line.replacen("     ", "    ", 1);
            }
            text.extend(format!("{line}{kind:<11} ").bytes());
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
                let here = name
                    .strip_prefix(b"-buffer")
                    .filter(|rest| rest.first().is_some_and(u8::is_ascii_whitespace));
                let name = here.unwrap_or(name).trim_ascii();
                let number = self.number;
                let is = |own: &Own, file| own.name == name && own.file == file;
                let some = |file| self.own.iter().any(|own| is(own, file));
                // Vim's reference manual, :delcommand: one for this file comes first.
                let file = if here.is_some() || some(Some(number)) {
                    Some(number)
                } else {
                    None
                };
                self.own.retain(|own| !is(own, file));
                if self.own.len() == count {
                    let error = if here.is_some() { NOT_HERE } else { NO_COMMAND };
                    return Err(self.blame(name, error));
                }
            }
        }
        Ok(())
    }

    /// The names of the own commands, for Tab.
    pub(crate) fn own_names(&self) -> impl Iterator<Item = &[u8]> {
        self.own.iter().map(|own| &own.name[..])
    }
    /// What the arguments of an own command are, and the function that knows them if it has one.
    pub(crate) fn own_completes(&self, name: &[u8]) -> Option<(&[u8], &[u8])> {
        match self.own_command(name) {
            Some(Ok(own)) => Some((&own.completes, &own.function)),
            _ => None,
        }
    }
    /// What the numbers in front of an own command count, if that is not lines.
    pub(crate) fn own_unit(&self, name: &[u8]) -> Option<super::more::Unit> {
        use super::more::Unit;
        match self.own_command(name) {
            Some(Ok(own)) if own.range == Range::None => Some(Unit::Count),
            Some(Ok(own)) => Some(match ADDRESSES[own.address].0 {
                "arguments" => Unit::Argument,
                "buffers" => Unit::Buffer,
                "loaded_buffers" => Unit::Loaded,
                "windows" => Unit::Window,
                "tabs" => Unit::Page,
                "quickfix" => Unit::Error(false, None),
                "other" => Unit::Count,
                _ => return None,
            }),
            _ => None,
        }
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
        if name.first().is_some_and(u8::is_ascii_uppercase) && self.own_command(name).is_none() {
            if let Err(error) = self.ask_for("CmdUndefined", name, out) {
                return Some(Err(error));
            }
        }
        let own = match self.own_command(name)? {
            Ok(own) => own.clone(),
            Err(error) => return Some(Err(self.blame(line, error))),
        };
        let bang = rest.starts_with(b"!");
        let end = super::ends::of_own(self, &rest[usize::from(bang)..], own.bar);
        *next = end.next;
        let plain = end.plain();
        let args = super::commands::trimmed(plain.as_deref().unwrap_or(end.args));
        // Measured: names of files are worked out before the command gets them, as one name or as
        // a text with names in it.
        let files = [&b"file"[..], b"dir", b"shellcmdline"].contains(&&own.completes[..]);
        let named_files = match own.takes {
            _ if !files || args.is_empty() => Ok(args.to_vec()),
            b'1' | b'?' => self.filename(args),
            _ => self.with_names(args),
        };
        let args = &match named_files {
            Ok(args) => args,
            Err(error) => return Some(Err(error)),
        }[..];
        // A number that is no line stays as it is, also at a closed fold.
        let counts = matches!(own.range, Range::Count(_) | Range::Number(_)) || own.address > 0;
        let range = if counts { named } else { range };
        let result = self.own_line(&own, bang, range, args);
        let mods = std::mem::take(&mut self.mods);
        let result = result.and_then(|line| {
            let script = own.script.unwrap_or(self.script);
            let new = self.speak_as(script);
            let script = std::mem::replace(&mut self.script, script);
            let result = self.apart(|editor| editor.execute(&line, input, out));
            self.script = script;
            self.speak(new);
            result
        });
        self.mods = mods;
        Some(result)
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
            let name = [&own.name[..], b"!"].concat();
            return Err(self.blame(&name, NO_BANG));
        }
        if range.is_some() && own.range == Range::None {
            return Err(super::more::NO_RANGE);
        }
        let mut args = args;
        let mut register = Vec::new();
        if let Some((&name, rest)) = args.split_first().filter(|_| own.register) {
            let counts = matches!(own.range, Range::Count(_));
            let is_name = match name {
                b'*' | b'+' => {
                    return Err(self.blame(&[&own.name[..], b" ", args].concat(), BAD_REGISTER));
                }
                b'0'..=b'9' => !counts,
                _ => name.is_ascii_alphabetic() || b"\"-_*+.%#:/".contains(&name),
            };
            if is_name {
                register.push(name);
                args = rest.trim_ascii_start();
            }
        }
        // What there is of those that the command counts, and which one is this one.
        let (first, here, last) = match self.own_unit(&own.name) {
            Some(super::more::Unit::Count) => (0, self.buffer.dot.max(1), usize::MAX),
            Some(unit) => self.units(unit),
            // A text without lines has no current one.
            None => (
                0,
                self.buffer.dot.min(self.buffer.len()).max(1),
                self.buffer.len().max(1),
            ),
        };
        let mut given = range.map(|range| range.1 as i64);
        let (low, mut high) = match own.range {
            Range::All => range.unwrap_or((first.max(1).min(last), last)),
            _ => range.unwrap_or((here, here)),
        };
        if high > last {
            return Err(ADDRESS);
        }
        if let Range::Count(_) = own.range {
            if let Some(count) = super::address::number(&mut args)? {
                args = args.trim_ascii_start();
                given = Some(count as i64);
                high = count;
            }
        }
        match own.takes {
            b'0' if !args.is_empty() => return Err(self.blame(args, "Trailing characters")),
            b'1' | b'+' if args.is_empty() => return Err("Argument required"),
            _ => {}
        }
        let count = given.unwrap_or(match own.range {
            Range::Count(usual) | Range::Number(usual) => usual,
            _ => -1,
        });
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
        let mods = self.modifiers();
        let mut line = Vec::new();
        let mut rest = &own.command[..];
        while let Some((&b, tail)) = rest.split_first() {
            let end = tail.iter().position(|&b| b == b'>').filter(|_| b == b'<');
            let new = end.and_then(|end| {
                Some(match &tail[..end] {
                    b"args" => args.to_vec(),
                    b"q-args" => quoted(args),
                    b"f-args" if matches!(own.takes, b'1' | b'?') => match args {
                        [] => Vec::new(),
                        _ => quoted(args),
                    },
                    b"f-args" => {
                        let words = words_of(args);
                        let words = words.iter().map(|word| quoted(word));
                        words.collect::<Vec<_>>().join(&b", "[..])
                    }
                    b"bang" => if bang { &b"!"[..] } else { b"" }.to_vec(),
                    b"line1" => low.to_string().into_bytes(),
                    b"line2" => high.to_string().into_bytes(),
                    b"count" => count.to_string().into_bytes(),
                    b"range" => vec![b'0' + self.addresses],
                    b"mods" => mods.clone(),
                    b"q-mods" => quoted(&mods),
                    b"reg" | b"register" => register.clone(),
                    b"q-reg" | b"q-register" => quoted(&register),
                    b"q-bang" => quoted(if bang { b"!" } else { b"" }),
                    b"q-line1" => quoted(low.to_string().as_bytes()),
                    b"q-line2" => quoted(high.to_string().as_bytes()),
                    b"q-count" => quoted(count.to_string().as_bytes()),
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

/// The number that an attribute has, if none came before it.
fn count(range: Range, text: &[u8]) -> Result<i64> {
    if matches!(range, Range::Number(_) | Range::Count(_)) {
        return Err(TWO_COUNTS);
    }
    let text = std::str::from_utf8(text).ok();
    text.and_then(|text| text.parse().ok()).ok_or(BAD_COUNT)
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
