//! What the shell knows for the editor of lines of bash: the commands, files,
//! variables, users, and hosts that can complete a word, and the expansions
//! that a key can ask for.
use crate::{
    ast::{Bytes, Name, Op, Part},
    builtins,
    directory::{absolute, canonical, logical},
    exec::{candidates, is_executable, Found},
    expand::Text,
    input::Input,
    parser::{is_keyword, keywords, Parser},
    programmed::Around,
    shell::{Opt, Shell},
    toggles::Toggle,
};
use bu_prompt::{
    complete::{common, Kind, Matches},
    editor::{Expansion, Host},
    expansion,
    history::History,
    settings::{Settings, Switch},
};
use std::{
    ffi::OsStr,
    fs,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
};

/// The characters that end a word for the completion, unless
/// `COMP_WORDBREAKS` names others.
pub const BREAKS: &[u8] = b" \t\n\"'@><=;|&(:";
/// Where the names of hosts are, unless `HOSTFILE` says.
const HOSTS: &[u8] = b"/etc/hosts";

/// The shell while its editor asks it for something.
pub struct Words<'a> {
    pub shell: &'a mut Shell,
    /// Whether the line is a command, and not one for `read`.
    pub command: bool,
    /// Whether the `$` of a file stays as it is, after one that expands.
    pub bare: bool,
}

/// A word that ends at the cursor, and what can stand there.
#[derive(Debug, Default, PartialEq)]
pub struct Place {
    pub start: usize,
    /// The quote that is open at the cursor, and its place.
    pub quote: Option<(u8, usize)>,
    /// Where the part after the last slash starts.
    pub tail: usize,
    /// Whether the word can be the name of a command.
    command: bool,
}

impl Place {
    pub fn find(line: &[u8], breaks: &[u8]) -> Self {
        let mut own = Self::default();
        // The quotes that `$(` in double quotes puts aside.
        let mut outer = Vec::new();
        // Where the word of the shell's language starts, which can have
        // several of the completion's.
        let mut word = 0;
        let mut first = true;
        let mut at = 0;
        while let Some(&b) = line.get(at) {
            let next = line.get(at + 1).copied();
            if let Some((quote, _)) = own.quote {
                if b == b'\\' && quote == b'"' {
                    at += 2;
                    continue;
                }
                if b == quote {
                    own.quote = None;
                } else if quote == b'"' && b == b'$' && next == Some(b'(') {
                    outer.push(own.quote.take());
                    at += 2;
                    (own.start, own.tail, word) = (at, at, at);
                    first = true;
                    continue;
                } else if b == b'/' {
                    own.tail = at + 1;
                }
                at += 1;
                continue;
            }
            match b {
                b'\\' => {
                    at += 2;
                    continue;
                }
                b'"' | b'\'' => {
                    own.quote = Some((b, at));
                    at += 1;
                    continue;
                }
                b'/' => own.tail = at + 1,
                _ => {}
            }
            at += 1;
            let blank = matches!(b, b' ' | b'\t');
            if blank || b"\n;|&()<>`".contains(&b) {
                let before = &line[word..at - 1];
                if b == b')' && !outer.is_empty() {
                    own.quote = outer.pop().flatten();
                }
                first = match b {
                    // An assignment and an open brace come before a command.
                    b' ' | b'\t' if before.is_empty() => first,
                    b' ' | b'\t' => first && (before == b"{" || is_assignment(before)),
                    b'<' | b'>' | b')' => false,
                    b'&' if next == Some(b'>') => false,
                    b'&' | b'|' if before.is_empty() => !line[..at - 1].ends_with(b">"),
                    _ => true,
                };
                word = at;
            }
            if blank || breaks.contains(&b) {
                own.start = at;
            }
            own.tail = own.tail.max(own.start);
        }
        own.command = first && own.start == word;
        own
    }
}

pub fn is_assignment(word: &[u8]) -> bool {
    let equals = word.iter().position(|&b| b == b'=');
    equals.is_some_and(|at| {
        let name = &word[..at];
        crate::parser::is_name(name.strip_suffix(b"+").unwrap_or(name))
    })
}

/// A word without its quotes, of which `open` is one that has no end.
pub fn unquoted(word: &[u8]) -> Bytes {
    let mut out = Vec::new();
    let mut quote = None;
    let mut bytes = word.iter().copied().peekable();
    while let Some(b) = bytes.next() {
        match quote {
            Some(own) if b == own => quote = None,
            Some(b'\'') => out.push(b),
            Some(_) if b == b'\\' && bytes.peek().is_some_and(|b| b"\"\\$`".contains(b)) => {
                out.extend(bytes.next());
            }
            Some(_) => out.push(b),
            None if b == b'\\' => out.extend(bytes.next()),
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            None => out.push(b),
        }
    }
    out
}

pub fn is_directory(path: &[u8]) -> bool {
    fs::metadata(OsStr::from_bytes(path)).is_ok_and(|file| file.is_dir())
}

fn or_here(path: &[u8]) -> &[u8] {
    if path.is_empty() {
        b"."
    } else {
        path
    }
}

/// The names in a directory. One that cannot be read has none.
fn names_in(path: &[u8]) -> impl Iterator<Item = Bytes> {
    let files = fs::read_dir(OsStr::from_bytes(or_here(path)));
    let files = files.into_iter().flatten().flatten();
    files.map(|file| file.file_name().into_vec())
}

/// Whether the start of a name is the typed one, for the two settings that
/// let characters stand for each other.
fn starts(name: &[u8], typed: &[u8], settings: &Settings) -> bool {
    let any_case = settings.is(Switch::CompletionIgnoreCase);
    let mapped = any_case && settings.is(Switch::CompletionMapCase);
    let same = |a: u8, b: u8| {
        a == b
            || any_case && a.eq_ignore_ascii_case(&b)
            || mapped && matches!((a, b), (b'-', b'_') | (b'_', b'-'))
    };
    name.len() >= typed.len() && name.iter().zip(typed).all(|(a, b)| same(*a, *b))
}

/// Whether one name becomes the other with one character more, less, or
/// changed, or with two in the other order.
fn is_near(name: &[u8], typed: &[u8]) -> bool {
    let same = name.iter().zip(typed).take_while(|(a, b)| a == b).count();
    let (a, b) = (&name[same..], &typed[same..]);
    let changed = !a.is_empty() && !b.is_empty() && a[1..] == b[1..];
    let swapped = a.len() > 1 && b.len() > 1 && [a[1], a[0]] == b[..2] && a[2..] == b[2..];
    changed || swapped || !a.is_empty() && a[1..] == *b || !b.is_empty() && *a == b[1..]
}

impl Shell {
    /// Whether a word expands without running a command or writing an error.
    pub fn is_quiet(&self, parts: &[Part]) -> bool {
        parts.iter().all(|part| match part {
            Part::Lit(_) | Part::Quoted(_) | Part::Tilde(_) => true,
            Part::Double(parts) => self.is_quiet(parts),
            Part::Param(param) => match (&param.name, &param.op) {
                (Name::Var(name), Op::Value) => {
                    !self.option(Opt::NoUnset) || self.value(name).is_some()
                }
                _ => false,
            },
            Part::Command(_) | Part::Arith(_) | Part::Brace(_) | Part::Varying(_) => false,
            Part::Process { .. } | Part::Raw(_) => false,
            Part::Unparsed { .. } | Part::Late { .. } => false,
        })
    }

    /// Expand a word that needs no command, for the editor.
    pub fn quiet_word(&mut self, word: &[u8]) -> Option<Text> {
        let mut input = Input::fragment(word.to_vec(), self.line);
        let word = Parser::new(&mut input, self).whole_word()?;
        if !self.is_quiet(&word.0) {
            return None;
        }
        self.expand_path(&word).ok()
    }

    /// The same for text without quotes. One that would run a command stays.
    pub fn quiet_text(&mut self, text: &[u8]) -> Bytes {
        let mut input = Input::fragment(text.to_vec(), self.line);
        let word = Parser::new(&mut input, self).prompt_text().ok();
        let word = word.filter(|word| self.is_quiet(&word.0));
        let value = word.and_then(|word| self.expand_text(&word).ok());
        value.unwrap_or_else(|| text.to_vec())
    }

    /// Every name that can start a command, once, and in order.
    pub fn command_names(&self, typed: &[u8], settings: &Settings) -> Vec<Bytes> {
        let bash = self.bash;
        let own = keywords().filter(|name| is_keyword(name.as_bytes(), bash));
        let own = own.chain(builtins::names(bash));
        let own = own.map(|name| name.as_bytes().to_vec());
        let mut all: Vec<Bytes> = own.filter(|name| !self.disabled.contains(name)).collect();
        all.extend(self.aliases.keys().cloned());
        all.extend(self.functions.keys().cloned());
        all.retain(|name| starts(name, typed, settings));
        let path = self.value(b"PATH").unwrap_or_default();
        // One directory often has several names, as `/bin` and `/usr/bin`.
        let mut seen = Vec::new();
        for directory in candidates(b"", &path) {
            let file = fs::metadata(OsStr::from_bytes(&directory));
            let Ok(own) = file.map(|file| (file.dev(), file.ino())) else {
                continue;
            };
            if seen.contains(&own) {
                continue;
            }
            seen.push(own);
            for name in names_in(&directory) {
                if starts(&name, typed, settings)
                    && is_executable(&[&directory[..], &name].concat())
                {
                    all.push(name);
                }
            }
        }
        all.sort_unstable();
        all.dedup();
        all
    }

    pub fn host_names(&self) -> Vec<Bytes> {
        let file = self.value(b"HOSTFILE").filter(|name| !name.is_empty());
        let file = file.unwrap_or_else(|| HOSTS.to_vec());
        let text = fs::read(OsStr::from_bytes(&file)).unwrap_or_default();
        let lines = text.split(|&b| b == b'\n');
        let lines = lines.map(|line| line.split(|&b| b == b'#').next().unwrap_or(line));
        let words = lines.flat_map(|line| {
            let words = line.split(|&b| b == b' ' || b == b'\t');
            // The address comes first. One of the sixth version is a name too.
            let address = line.first().is_some_and(u8::is_ascii_digit);
            let words = words.filter(|word| !word.is_empty());
            words.skip(usize::from(address))
        });
        let mut all: Vec<_> = words.map(<[u8]>::to_vec).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// The files in a directory whose names start with a text.
    pub fn file_names(&self, directory: &[u8], typed: &[u8], settings: &Settings) -> Vec<Bytes> {
        let hidden = settings.is(Switch::MatchHiddenFiles);
        let mut names: Vec<_> = names_in(directory)
            .chain([b".".to_vec(), b"..".to_vec()])
            .filter(|name| {
                let dots = matches!(&name[..], b"." | b"..");
                let shown = typed.starts_with(b".") || !name.starts_with(b".") || hidden && !dots;
                shown && starts(name, typed, settings)
            })
            .collect();
        names.sort_unstable();
        names
    }

    /// Take the names out that `FIGNORE` does not want.
    pub fn drop_ignored(&self, names: &mut Vec<Bytes>) {
        let ignored = self.value(b"FIGNORE").unwrap_or_default();
        let ends: Vec<_> = ignored
            .split(|&b| b == b':')
            .filter(|end| !end.is_empty())
            .collect();
        if ends.is_empty() {
            return;
        }
        let kept = |name: &Bytes| {
            !ends
                .iter()
                .any(|end| name.len() > end.len() && name.ends_with(end))
        };
        if self.toggles.is(Toggle::ForceIgnore) || names.iter().any(kept) {
            names.retain(kept);
        }
    }

    /// The path with one error less in each part of it that is not there.
    pub fn corrected_path(&self, path: &[u8]) -> Option<Bytes> {
        let exists = |path: &[u8]| fs::symlink_metadata(OsStr::from_bytes(path)).is_ok();
        let mut out = Vec::new();
        for (i, part) in path.split(|&b| b == b'/').enumerate() {
            if i > 0 {
                out.push(b'/');
            }
            let whole = [&out[..], part].concat();
            if part.is_empty() || exists(&whole) {
                out = whole;
                continue;
            }
            let near = names_in(&out).filter(|name| is_near(name, part)).min()?;
            out.extend(near);
        }
        Some(out)
    }
}

/// How a word of a line can be completed.
pub struct Word<'a> {
    line: &'a [u8],
    place: Place,
    /// The part after the last slash, without its quotes.
    pub typed: Bytes,
    settings: &'a Settings,
}

impl<'a> Word<'a> {
    pub fn new(line: &'a [u8], place: Place, settings: &'a Settings) -> Self {
        let typed = match place.quote {
            // A quote from before the last slash is still open there.
            Some((quote, at)) if at < place.tail => {
                unquoted(&[&[quote][..], &line[place.tail..]].concat())
            }
            _ => unquoted(&line[place.tail..]),
        };
        Self {
            line,
            place,
            typed,
            settings,
        }
    }

    fn raw(&self) -> &[u8] {
        &self.line[self.place.start..]
    }

    /// Whether the word is one name without a slash.
    fn is_simple(&self) -> bool {
        self.place.tail == self.place.start
    }

    /// Whether the sign before the name of a host comes before the word.
    fn follows_at(&self) -> bool {
        self.line[..self.place.start].ends_with(b"@")
    }

    /// Matches that replace the last part of the word, or all of a word that
    /// has no slash.
    pub fn matches(&self, names: Vec<Bytes>, suffix: &[u8]) -> Matches {
        let Place {
            start, quote, tail, ..
        } = self.place;
        Matches {
            start,
            head: self.line[start..tail].to_vec(),
            typed: self.typed.len(),
            quote: quote.map(|(quote, _)| quote),
            opens: quote.is_some_and(|(_, at)| at >= tail),
            names,
            suffix: suffix.to_vec(),
            ..Matches::default()
        }
    }

    /// Matches that replace all of the word.
    pub fn whole(&self, names: Vec<Bytes>) -> Matches {
        Matches {
            start: self.place.start,
            quote: self.place.quote.map(|(quote, _)| quote),
            opens: true,
            names,
            suffix: b" ".to_vec(),
            ..Matches::default()
        }
    }

    fn variables(&self, shell: &Shell) -> Option<Matches> {
        let word = &self.typed;
        let braces = word.starts_with(b"${");
        let name = word.strip_prefix(if braces { &b"${"[..] } else { b"$" });
        let name = name.unwrap_or(word);
        let signs: [&[u8]; 2] = match (braces, word.starts_with(b"$")) {
            (true, _) => [b"${", b"}"],
            (_, true) => [b"$", b""],
            // The key for variables also completes a name alone.
            _ => [b"", b""],
        };
        let names = shell.names().filter(|own| own.starts_with(name));
        let mut names: Vec<_> = names.cloned().collect();
        let whole = |own: &Bytes| [signs[0], own, signs[1]].concat();
        names.sort_unstable();
        let first = names.first().filter(|_| names.len() == 1);
        let directory = first.and_then(|name| shell.value(name));
        let directory = directory.is_some_and(|value| is_directory(&value));
        let names: Vec<_> = names.iter().map(whole).collect();
        Some(Matches {
            ready: true,
            ..self.matches(names, if directory { b"/" } else { b" " })
        })
    }

    fn users(&self) -> Option<Matches> {
        let name = self.typed.strip_prefix(b"~").unwrap_or(&self.typed);
        let users = bu_sys::accounts::database::users().into_iter();
        let mut names: Vec<_> = users.map(|user| (user.name, user.home)).collect();
        names.retain(|(own, _)| own.starts_with(name));
        names.sort_unstable();
        names.dedup();
        if !self.typed.starts_with(b"~") {
            // The key for users also completes a name alone.
            let names = names.into_iter().map(|(name, _)| name).collect();
            return Some(self.matches(names, b" "));
        }
        let single = names.len() == 1;
        let whole = |(name, home): (Bytes, Bytes)| {
            // A list shows which of them have a directory.
            let slash: &[u8] = if !single && is_directory(&home) {
                b"/"
            } else {
                b""
            };
            [b"~", &name[..], slash].concat()
        };
        let suffix: &[u8] = match names.first() {
            Some((_, home)) if is_directory(home) => b"/",
            _ => b" ",
        };
        let names = names.into_iter().map(whole).collect();
        Some(Matches {
            ready: true,
            ..self.matches(names, suffix)
        })
    }

    fn hosts(&self, shell: &Shell) -> Option<Matches> {
        // The word can also have the name of a user before the sign.
        let at = self.typed.iter().rposition(|&b| b == b'@');
        let own = at.map_or(0, |at| at + 1);
        let before = &self.typed[..own];
        let names = shell.host_names().into_iter();
        let names = names.filter(|name| name.starts_with(&self.typed[own..]));
        let sign: &[u8] = if self.follows_at() { b"@" } else { b"" };
        let names = names.map(|name| [sign, before, &name].concat());
        let found = self.matches(names.collect(), b" ");
        Some(Matches {
            start: found.start - sign.len(),
            typed: found.typed + sign.len(),
            ready: true,
            ..found
        })
    }

    fn commands(&self, shell: &mut Shell) -> Option<Matches> {
        if self.is_simple() {
            let names = shell.command_names(&self.typed, self.settings);
            return Some(Matches {
                ready: true,
                commands: true,
                ..self.matches(names, b" ")
            });
        }
        let mut found = self.files(shell)?;
        let usable = |name: &Bytes| {
            let path = [&found.directory[..], name].concat();
            is_directory(&path) || is_executable(&path)
        };
        found.names.retain(usable);
        self.finish(&mut found);
        Some(found)
    }

    /// The part of the word before the names of files, and the directory
    /// that it names.
    pub fn directory(&self, shell: &mut Shell) -> (Bytes, Bytes) {
        let Place {
            start, quote, tail, ..
        } = self.place;
        let mut head = self.line[start..tail].to_vec();
        let mut word = head.clone();
        let inside = quote.filter(|(_, at)| *at < tail).map(|(quote, _)| quote);
        word.extend(inside);
        let expanded = shell.quiet_word(&word).map(|text| text.bytes().to_vec());
        let mut path = expanded.unwrap_or_else(|| unquoted(&word));
        let toggles = &shell.toggles;
        let mut shows = toggles.is(Toggle::DirExpand);
        shows |= head.starts_with(b"~") && self.settings.is(Switch::ExpandTilde);
        if toggles.is(Toggle::DirSpell) && !path.is_empty() && !is_directory(&path) {
            if let Some(corrected) = shell.corrected_path(&path) {
                path = corrected;
                shows = true;
            }
        }
        // bash(1): direxpand replaces the name with the result of its
        // expansions. A tilde without another expansion stays.
        let varies = head.iter().any(|b| b"$`".contains(b));
        let kept = !varies && !self.settings.is(Switch::ExpandTilde) && head.starts_with(b"~");
        if shows && !kept && path != unquoted(&word) {
            let mut shown = path.clone();
            if varies && !self.place.command {
                let from = logical(shell).unwrap_or_default();
                let full = absolute(&path, &from);
                shown = canonical(&full).unwrap_or(full);
                if !shown.ends_with(b"/") {
                    shown.push(b'/');
                }
            }
            head = quoted(&shown, inside, true, BREAKS);
            if let Some(quote) = inside {
                head.insert(0, quote);
            }
        }
        (head, path)
    }

    fn files(&self, shell: &mut Shell) -> Option<Matches> {
        let (head, directory) = self.directory(shell);
        let mut names = shell.file_names(&directory, &self.typed, self.settings);
        shell.drop_ignored(&mut names);
        let mut found = self.matches(names, b" ");
        found.head = head;
        found.directory = directory;
        found.files = true;
        self.finish(&mut found);
        Some(found)
    }

    /// Give a directory its slash.
    pub fn finish(&self, found: &mut Matches) {
        let [name] = &found.names[..] else {
            return;
        };
        let path = [&found.directory[..], name].concat();
        found.suffix = if name.ends_with(b"/") {
            Vec::new()
        } else {
            let slash = slash_of(&path, *name == self.typed, self.settings);
            slash.unwrap_or(b" ").to_vec()
        };
    }

    /// The files that the word matches as a pattern.
    fn pattern(&self, shell: &mut Shell, more: &[u8]) -> Option<Matches> {
        if self.place.quote.is_some() {
            return None;
        }
        let text = shell.quiet_word(&[self.raw(), more].concat())?;
        let names = shell.found_paths(&text);
        let mut found = Matches {
            head: Vec::new(),
            typed: 0,
            files: true,
            ..self.matches(names, b" ")
        };
        if let [name] = &found.names[..] {
            if is_directory(name) {
                found.suffix = b"/".to_vec();
            }
        }
        Some(found)
    }
}

/// What follows the name of a directory, or nothing if the path is not one.
fn slash_of(path: &[u8], typed: bool, settings: &Settings) -> Option<&'static [u8]> {
    if !is_directory(path) {
        return None;
    }
    let file = fs::symlink_metadata(OsStr::from_bytes(path));
    let link = file.is_ok_and(|file| file.is_symlink());
    // The name of a link gets it once the whole name is there.
    let marked = !link || settings.is(Switch::MarkSymlinkedDirectories) || typed;
    let slash = marked && settings.is(Switch::MarkDirectories);
    Some(if slash { b"/" } else { b"" })
}

/// Whether a name has a character that a shell reads as more than itself.
fn needs_quotes(name: &[u8]) -> bool {
    name.iter()
        .any(|b| b" \t\n\\\"'`$><=;|&({)[*?!:@#~".contains(b))
}

/// Text as a part of a word, inside a quote or not. `first` is whether the
/// word starts with it.
fn quoted(text: &[u8], quote: Option<u8>, first: bool, breaks: &[u8]) -> Bytes {
    // After a backslash a newline would be gone.
    if quote.is_none() && text.contains(&b'\n') {
        return [b"'", &quoted(text, Some(b'\''), first, breaks)[..], b"'"].concat();
    }
    if quote.is_none() && !needs_quotes(text) {
        return text.to_vec();
    }
    let mut out = Vec::new();
    for (i, &b) in text.iter().enumerate() {
        match (quote, b) {
            (Some(b'\''), b'\'') => out.extend(b"'\\''"),
            (Some(b'\''), _) => out.push(b),
            (Some(_), _) => {
                out.extend(b"\"\\$`".contains(&b).then_some(b'\\'));
                out.push(b);
            }
            _ => {
                let special = b" \t\\\"'`$><;|&({})[]*?!^".contains(&b)
                    || b":=@".contains(&b) && breaks.contains(&b)
                    || first && i == 0 && b"~#".contains(&b);
                out.extend(special.then_some(b'\\'));
                out.push(b);
            }
        }
    }
    out
}

/// A value that takes the place of `$x` in a line, with a backslash before
/// each character that the shell would read as syntax.
fn protected(text: &[u8], double: bool) -> Bytes {
    let special: &[u8] = if double {
        b"\"$`\\"
    } else {
        b"\"'$`\\|&;()<>!"
    };
    let mut out = Vec::new();
    for &b in text {
        if b == b'\n' && !double {
            // After a backslash it would be gone.
            out.extend(b"'\n'");
            continue;
        }
        out.extend(special.contains(&b).then_some(b'\\'));
        out.push(b);
    }
    out
}

impl Host for Words<'_> {
    fn matches(
        &mut self,
        line: &[u8],
        point: usize,
        kind: Kind,
        settings: &Settings,
    ) -> Option<Matches> {
        let mut found = self.find(line, point, kind, settings)?;
        self.unquote_events(line, point, &mut found);
        let word = line.get(found.start..point).unwrap_or_default();
        let varies = word.iter().enumerate();
        let mut varies = varies.filter(|(i, &b)| b == b'$' && (*i == 0 || word[i - 1] != b'\\'));
        let full = self.shell.toggles.is(Toggle::CompleteFullQuote);
        let shows = self.shell.toggles.is(Toggle::DirExpand);
        self.bare =
            !full && !shows && found.files && found.quote.is_none() && varies.next().is_some();
        Some(found)
    }

    fn makes(&mut self, line: &[u8], point: usize) -> bool {
        self.command && self.shell.is_programmed(line, point)
    }

    fn quote(&mut self, text: &[u8], quote: Option<u8>, starts: bool) -> Bytes {
        if quote == Some(b'"') && self.command && self.shell.option(Opt::HistExpand) {
            // An event expands in double quotes, also after a backslash.
            let event = self.shell.event_rules().event;
            let parts = text.split(|&b| b == event);
            let parts: Vec<_> = parts.map(|part| quoted(part, quote, false, b"")).collect();
            return parts.join(&[b"\"\\", &[event][..], b"\""].concat()[..]);
        }
        let breaks = self.shell.value(b"COMP_WORDBREAKS");
        let breaks = breaks.as_deref().unwrap_or(BREAKS);
        if self.bare && quote.is_none() {
            let parts = text.split(|&b| b == b'$');
            let parts: Vec<_> = parts
                .map(|part| quoted(part, quote, false, breaks))
                .collect();
            return parts.join(&b'$');
        }
        quoted(text, quote, starts, breaks)
    }

    fn needs_quotes(&mut self, name: &[u8]) -> bool {
        needs_quotes(name)
    }

    fn slash(&mut self, path: &[u8], typed: bool, settings: &Settings) -> Option<&'static [u8]> {
        slash_of(path, typed, settings)
    }

    fn kind_of(&mut self, path: &[u8]) -> Option<u8> {
        use std::os::unix::fs::FileTypeExt;
        let own = fs::symlink_metadata(OsStr::from_bytes(path))
            .ok()?
            .file_type();
        if is_directory(path) {
            return Some(b'/');
        }
        if own.is_symlink() {
            Some(b'@')
        } else if own.is_socket() {
            Some(b'=')
        } else if own.is_fifo() {
            Some(b'|')
        } else if own.is_char_device() {
            Some(b'%')
        } else if own.is_block_device() {
            Some(b'#')
        } else {
            is_executable(path).then_some(b'*')
        }
    }

    fn kinds(&mut self, path: &[u8], follows: bool) -> Vec<&'static str> {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let path = OsStr::from_bytes(path);
        let Ok(mut file) = fs::symlink_metadata(path) else {
            return Vec::new();
        };
        if file.file_type().is_symlink() {
            match fs::metadata(path) {
                Err(_) if follows => return vec!["or"],
                Err(_) => return vec!["or", "ln"],
                Ok(target) if follows => file = target,
                Ok(_) => return vec!["ln"],
            }
        }
        let kind = file.file_type();
        let mode = file.permissions().mode();
        let has = |bits: u32| mode & bits == bits;
        let kinds: &[(bool, &str)] = if kind.is_dir() {
            &[
                (has(0o1002), "tw"),
                (has(0o2), "ow"),
                (has(0o1000), "st"),
                (true, "di"),
            ]
        } else if kind.is_file() {
            &[
                (has(0o4000), "su"),
                (has(0o2000), "sg"),
                (mode & 0o111 != 0, "ex"),
                (true, "fi"),
            ]
        } else {
            &[
                (kind.is_fifo(), "pi"),
                (kind.is_socket(), "so"),
                (kind.is_block_device(), "bd"),
                (kind.is_char_device(), "cd"),
            ]
        };
        let fits = kinds.iter().filter(|(fits, _)| *fits);
        fits.map(|(_, kind)| *kind).collect()
    }

    fn program(&mut self, name: &[u8]) -> Option<Bytes> {
        let path = self.shell.value(b"PATH").unwrap_or_default();
        match self.shell.search_path(name, &path) {
            Found::Path(path) => Some(path),
            _ => None,
        }
    }

    fn colors(&self) -> Bytes {
        self.shell.value(b"LS_COLORS").unwrap_or_default()
    }

    fn home(&mut self, user: &[u8]) -> Option<Bytes> {
        self.shell.tilde(user)
    }

    fn expand(
        &mut self,
        line: &[u8],
        how: Expansion,
        history: &History,
    ) -> Result<Option<Bytes>, Bytes> {
        let mut text = line.to_vec();
        if how != Expansion::Alias {
            let rules = self.shell.event_rules();
            let memory = &mut self.shell.past.memory;
            if rules.event != 0 {
                let found = expansion::expand(&text, history, history.len(), memory, rules);
                text = found.map_err(|message| self.shell.located(&message))?.text;
            }
        }
        if how != Expansion::History {
            let blank = |b: &u8| matches!(b, b' ' | b'\t');
            let start = text.iter().position(|b| !blank(b)).unwrap_or(text.len());
            let rest = &text[start..];
            let end = rest.iter().position(|b| b" \t\n;|&()<>".contains(b));
            let end = start + end.unwrap_or(rest.len());
            if let Some(value) = self.shell.aliases.get(&text[start..end]) {
                text.splice(start..end, value.clone());
            }
        }
        if how == Expansion::Shell {
            text = self.expand_values(&text);
        }
        Ok(Some(text))
    }

    fn glob(&mut self, pattern: &[u8]) -> Vec<Bytes> {
        match self.shell.quiet_word(pattern) {
            Some(text) => self.shell.found_paths(&text),
            None => Vec::new(),
        }
    }

    fn corrected(&mut self, word: &[u8]) -> Option<Bytes> {
        let path = unquoted(word);
        let found = self.shell.corrected_path(&path)?;
        (found != path).then(|| self.quote(&found, None, true))
    }

    fn version(&self) -> Bytes {
        let line = bu_diag::version_line(self.shell.program.name, self.shell.program.version);
        [line.as_bytes(), b"\n"].concat()
    }
}

/// The place after `${...}`, which can have others in it.
pub fn after_braces(line: &[u8], start: usize) -> usize {
    let mut at = start + 2;
    while let Some(&b) = line.get(at) {
        at = match b {
            b'}' => return at + 1,
            b'$' if line.get(at + 1) == Some(&b'{') => after_braces(line, at),
            _ => expansion::after_quoted(line, at),
        };
    }
    line.len()
}

impl Words<'_> {
    /// What can stand at a place in the line.
    fn find(
        &mut self,
        line: &[u8],
        point: usize,
        kind: Kind,
        settings: &Settings,
    ) -> Option<Matches> {
        let shell = &mut *self.shell;
        let breaks = shell.value(b"COMP_WORDBREAKS");
        let line = &line[..point];
        let mut place = Place::find(line, breaks.as_deref().unwrap_or(BREAKS));
        // A backslash is there to avoid the aliases, and names no command.
        place.command |= shell.bash && Around::starts_command(line, place.start);
        place.command &= self.command && !line[place.start..].starts_with(b"\\");
        let word = Word::new(line, place, settings);
        let some = |found: Option<Matches>| found.filter(|found| !found.names.is_empty());
        match kind {
            Kind::Commands => return word.commands(shell),
            Kind::Files => return word.files(shell),
            Kind::Users => return word.users(),
            Kind::Hosts => return word.hosts(shell),
            Kind::Variables => return word.variables(shell),
            Kind::Glob => return word.pattern(shell, b"*"),
            Kind::Any => {}
            Kind::Paths => {
                let found = some(word.files(shell));
                let magic = word.raw().iter().any(|b| b"*?[".contains(b));
                return match found {
                    None if magic => word.pattern(shell, b""),
                    found => found,
                };
            }
        }
        let open = word.place.quote.map(|(_, at)| at + 1);
        let start = open.unwrap_or(word.place.start).max(word.place.start);
        if word.is_simple() && line[start..].starts_with(b"$") && !line[..start].ends_with(b"\\") {
            let found = word.variables(shell);
            // Outside double quotes the word can be the name of a file as well.
            let double = matches!(word.place.quote, Some((b'"', _)));
            if double || some(found.clone()).is_some() {
                return found;
            }
        }
        if word.is_simple() && word.raw().starts_with(b"~") {
            if let Some(found) = some(word.users()) {
                return Some(found);
            }
        }
        let after_at = word.follows_at() || word.typed.contains(&b'@');
        if after_at && word.is_simple() && open.is_none() && shell.toggles.is(Toggle::HostComplete)
        {
            if let Some(found) = some(word.hosts(shell)) {
                return Some(found);
            }
        }
        let magic = word.place.quote.is_none() && word.raw().iter().any(|b| b"*?[".contains(b));
        let found = if word.place.command {
            let empty = line.iter().all(|b| matches!(b, b' ' | b'\t'));
            if empty && shell.toggles.is(Toggle::NoEmptyCommands) {
                return None;
            }
            word.commands(shell)
        } else {
            word.files(shell)
        };
        match some(found) {
            None if magic => {
                let mut found = word.pattern(shell, b"")?;
                shell.drop_ignored(&mut found.names);
                if word.place.command {
                    let usable = |name: &Bytes| is_directory(name) || is_executable(name);
                    found.names.retain(usable);
                }
                found.pattern = true;
                if let [name] = &found.names[..] {
                    let suffix = if is_directory(name) { b"/" } else { b" " };
                    found.suffix = suffix.to_vec();
                }
                Some(found)
            }
            found => found,
        }
    }

    /// Give a word with `!` backslashes in place of its double quote, where
    /// that character would start an expansion of the history.
    pub fn unquote_events(&self, line: &[u8], point: usize, found: &mut Matches) {
        let event = self.shell.event_rules().event;
        let expands = self.command && self.shell.option(Opt::HistExpand);
        let closed = line[point..].starts_with(b"\"");
        if !expands || found.ready || closed || found.quote != Some(b'"') {
            return;
        }
        let old = &line[found.start..point];
        let whole = old.starts_with(b"\"") && !old.iter().any(|b| b"$`".contains(b));
        let start = common(&found.names, false);
        if whole && [&found.head[..], &start].concat().contains(&event) {
            found.head = self.escaped(&unquoted(&found.head), true);
            (found.quote, found.opens) = (None, false);
        }
    }

    fn escaped(&self, text: &[u8], starts: bool) -> Bytes {
        let breaks = self.shell.value(b"COMP_WORDBREAKS");
        quoted(text, None, starts, breaks.as_deref().unwrap_or(BREAKS))
    }

    /// Replace variables, commands, and arithmetic in a line. What a quote
    /// protects, and the quotes, stay. No character of a value has a meaning
    /// for the shell that it did not have as a value.
    fn expand_values(&mut self, line: &[u8]) -> Bytes {
        let mut out = Vec::new();
        let mut at = 0;
        let mut double = false;
        while let Some(&b) = line.get(at) {
            let next = line.get(at + 1);
            let starts = b == b'`' || b == b'$' && next.is_some_and(|b| !b"'\"".contains(b));
            let end = match b {
                b'"' => {
                    double = !double;
                    at + 1
                }
                b'\'' if double => at + 1,
                b'$' if next == Some(&b'{') => after_braces(line, at),
                b'$' if next.is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') => {
                    let name = line[at + 1..].iter();
                    let name = name.take_while(|b| b.is_ascii_alphanumeric() || **b == b'_');
                    at + 1 + name.count()
                }
                b'$' if next.is_some_and(|b| b"0123456789?!#$@*-".contains(b)) => at + 2,
                _ => expansion::after_quoted(line, at),
            };
            let part = &line[at..end];
            let value = starts.then(|| self.shell.expand_prompt(part.to_vec()));
            match value {
                Some(Ok(text)) => out.extend(protected(&text, double)),
                _ => out.extend(part),
            }
            at = end;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{is_near, Place, BREAKS};

    #[test]
    fn the_place_says_what_the_word_is() {
        // The line, where the word starts, and whether it is a command.
        let cases: [(&[u8], usize, bool); 16] = [
            (b"ca", 0, true),
            (b"cat fi", 4, false),
            (b"x=1 ca", 4, true),
            (b"x=fi", 2, false),
            (b"a; ca", 3, true),
            (b"a|ca", 2, true),
            (b"a >fi", 3, false),
            (b"a >| fi", 5, false),
            (b"a 2>&1 fi", 7, false),
            (b"{ ca", 2, true),
            (b"{ca", 0, true),
            (b"echo \"$(ca", 8, true),
            (b"echo \"$(ca fi", 11, false),
            (b"cat my\\ fi", 4, false),
            (b"cat \"my fi", 4, false),
            (b"a & ca", 4, true),
        ];
        for (line, start, command) in cases {
            let place = Place::find(line, BREAKS);
            let text = String::from_utf8_lossy(line);
            assert_eq!((place.start, place.command), (start, command), "{text}");
        }
    }

    #[test]
    fn near_names_differ_in_one_place() {
        for typed in [&b"alpa"[..], b"alphaa", b"alpna", b"aplha"] {
            assert!(is_near(b"alpha", typed));
        }
        for typed in [&b"alxx"[..], b"beta", b"alphabe"] {
            assert!(!is_near(b"alpha", typed));
        }
    }
}
