//! The command line and the files of -K: options, their values, and which
//! transfers they are for. The errors are the reference's, word for word.
use super::{
    config, console, split,
    table::{self, Rule, Takes},
    trace,
    variable::{escape, Variables, Wrong},
    Payload,
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
    os::unix::ffi::OsStrExt,
    sync::Arc,
};

/// A string of the command line, which lives as long as the command.
pub(crate) type Text = &'static [u8];

/// One use of an option. `on` is false after --no-.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Given {
    pub(crate) name: &'static str,
    pub(crate) value: Option<Text>,
    pub(crate) on: bool,
}

/// The options of one set of transfers, in their order.
#[derive(Default)]
pub(crate) struct Options {
    list: Vec<Given>,
    /// What -d, --json, and their relatives send. The body shares it.
    pub(crate) data: Option<Arc<Vec<u8>>>,
    /// The standard input that a -F asks for, as only one can have it.
    pub(crate) typed: Option<Vec<u8>>,
    /// The lines of -H and of --proxy-header, with those of files.
    pub(crate) headers: Vec<Vec<u8>>,
    pub(crate) proxy_headers: Vec<Vec<u8>>,
    /// What --url-query adds.
    pub(crate) query: Option<Vec<u8>>,
    /// The format of -w.
    pub(crate) format: Option<Vec<u8>>,
}
impl Options {
    /// The options alone, for what outlives the step that has them.
    pub(crate) fn copy(&self) -> Self {
        Self {
            list: self.list.clone(),
            ..Self::default()
        }
    }
    /// These options alone, for a request that is not the user's.
    pub(crate) fn only(list: impl Iterator<Item = Given>) -> Self {
        Self {
            list: list.collect(),
            ..Self::default()
        }
    }
    /// Turn a switch on.
    pub(crate) fn switch(&mut self, name: &'static str) {
        self.list.push(Given {
            name,
            value: None,
            on: true,
        });
    }
    /// Whether a switch is on. Its last use counts.
    pub(crate) fn has(&self, key: &str) -> bool {
        self.find(key).is_some_and(|given| given.on)
    }
    /// Whether a switch is off by its --no- form.
    pub(crate) fn lacks(&self, key: &str) -> bool {
        self.find(key).is_some_and(|given| !given.on)
    }
    fn find(&self, key: &str) -> Option<&Given> {
        self.list.iter().rev().find(|given| given.name == key)
    }
    pub(crate) fn get(&self, key: &str) -> Option<Text> {
        self.find(key)?.value
    }
    /// Give an option another value.
    pub(crate) fn set(&mut self, name: &'static str, value: Vec<u8>) {
        self.list.push(Given {
            name,
            value: Some(value.leak()),
            on: true,
        });
    }
    /// Which of these options came last.
    pub(crate) fn last<'n>(&self, names: &[&'n str]) -> Option<&'n str> {
        let mut options = self.list.iter().rev().filter(|given| given.on);
        options.find_map(|o| names.iter().find(|name| **name == o.name).copied())
    }
    /// Every use of these options.
    pub(crate) fn uses<'s>(&'s self, names: &'s [&str]) -> impl Iterator<Item = Given> + 's {
        let options = self.list.iter().copied();
        options.filter(|given| names.contains(&given.name))
    }
    /// Every value of an option that can be repeated.
    pub(crate) fn all<'s>(&'s self, key: &'s str) -> impl Iterator<Item = Text> + 's {
        let options = self.list.iter().filter(move |given| given.name == key);
        options.filter_map(|given| given.value)
    }
    /// The value of an option that takes a whole number.
    pub(crate) fn number(&self, key: &str) -> Option<u64> {
        number(self.get(key)?)
    }
    /// The value of an option that takes a number of bytes, where 0 is no
    /// limit.
    pub(crate) fn size(&self, key: &str) -> Option<u64> {
        size(self.get(key)?).ok().filter(|size| *size > 0)
    }
    /// The parts of -d as a body.
    pub(crate) fn payload(&self) -> Option<Payload> {
        let kind = if self.has("json") {
            b"application/json".as_slice()
        } else {
            b"application/x-www-form-urlencoded"
        };
        self.data.as_ref().map(|bytes| Payload {
            bytes: bytes.clone().into(),
            kind: Some(kind.to_vec()),
            sized: true,
            asks: false,
        })
    }
}

/// Where a transfer writes.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Output {
    File(Text),
    /// The name that the URL or the server gives.
    Remote,
}
/// A URL of the command line, or of the file of --url.
#[derive(Clone, Copy)]
pub(crate) struct Address {
    pub(crate) text: Text,
    /// A URL of a file is no pattern, and it names its output.
    pub(crate) listed: bool,
    /// It names its output, as --remote-name-all before it asks for.
    pub(crate) names: bool,
}
/// The transfers between two --next.
#[derive(Default)]
pub(crate) struct Operation {
    pub(crate) opts: Options,
    pub(crate) urls: Vec<Address>,
    /// The nth output and the nth upload go with the nth URL.
    pub(crate) outputs: Vec<Output>,
    pub(crate) uploads: Vec<Text>,
}

/// Why there is nothing to transfer.
#[derive(Debug, PartialEq)]
pub(crate) enum Stop {
    /// The option asked for a text and got it.
    Shown,
    /// The options are wrong, which the user was told.
    Failed(u8),
}

/// What is wrong with an option.
#[derive(Clone, Copy)]
enum Fault {
    Unknown,
    Bare,
    Improper,
    Negative,
    Large,
    Misused,
    Blank,
    Fixed,
    Unread,
    Lacking,
    Protocol,
    Expansion,
    Shown,
}
impl Fault {
    fn text(self) -> (u8, &'static str) {
        match self {
            Self::Unknown => (2, "is unknown"),
            Self::Bare => (2, "requires parameter"),
            Self::Improper => (2, "expected a proper numerical parameter"),
            Self::Negative => (2, "expected a positive numerical parameter"),
            Self::Large => (2, "too large number"),
            Self::Misused => (2, "is badly used here"),
            Self::Blank => (2, "blank argument where content is expected"),
            Self::Fixed => (2, "the given option cannot be reversed with a --no- prefix"),
            Self::Unread => (26, "error encountered when reading a file"),
            Self::Lacking => (2, "the installed libcurl version does not support this"),
            Self::Protocol => (1, "a specified protocol is unsupported by libcurl"),
            Self::Expansion => (2, "variable expansion failure"),
            Self::Shown => (0, ""),
        }
    }
}
type Result<T> = std::result::Result<T, Fault>;

#[derive(Default)]
struct Parser {
    done: Vec<Operation>,
    now: Operation,
    global: Vec<Given>,
    variables: Variables,
    depth: usize,
    /// Whether the line of a file gives a switch a value that says no. The original turns the
    /// switch on, which can trust a wrong server or replace a file.
    no: bool,
    /// How many words of the command line are left, with the one that is read now.
    left: usize,
}

/// Options come from the startup file, then from the command line. A file
/// that -K names is read in place.
pub(crate) fn parse(args: &[OsString]) -> std::result::Result<Vec<Operation>, Stop> {
    let mut parser = Parser::default();
    if !config::disabled(args) {
        if let Some(path) = config::startup() {
            // What comes before a mistake counts, and the transfers go ahead.
            let _ = parser.lines(path.as_bytes());
            parser.depth = 0;
        }
    }
    parser.left = args.len();
    let mut args = args
        .iter()
        .map(|word| -> Text { word.as_bytes().to_vec().leak() });
    let mut next = args.next();
    let mut options = true;
    while let Some(word) = next {
        next = args.next();
        let result = if options && word == b"--" {
            options = false;
            Ok(false)
        } else if options && word.starts_with(b"-") {
            parser.option(word, next)
        } else {
            parser.address(word).map(|()| false)
        };
        match result.and_then(|taken| parser.single().map(|()| taken)) {
            Ok(true) => {
                next = args.next();
                parser.left -= 2;
            }
            Ok(false) => parser.left -= 1,
            Err(Fault::Shown) => return Err(Stop::Shown),
            Err(fault) => {
                let (code, text) = fault.text();
                let word = String::from_utf8_lossy(word);
                console::say(format!("curl: option {word}: {text}\n").as_bytes());
                console::hint();
                return Err(Stop::Failed(code));
            }
        }
    }
    let Parser {
        mut done,
        now,
        global,
        ..
    } = parser;
    done.push(now);
    for operation in &mut done {
        operation.opts.list.extend(&global);
    }
    Ok(done)
}

impl Parser {
    /// One file cannot hold the tags of two URLs.
    fn single(&self) -> Result<()> {
        let tagged = |name| self.now.opts.has(name);
        if self.now.urls.len() < 2 || !(tagged("etag-save") || tagged("etag-compare")) {
            return Ok(());
        }
        console::detail("The etag options only work on a single URL");
        Err(Fault::Misused)
    }
    /// Keep a password from the list of processes, which anyone can read. It is the end of the
    /// word that has `after` words behind it.
    fn hide(&self, rule: &Rule, value: Text, after: usize) {
        if self.depth == 0 && table::SECRET.contains(&rule.name) {
            bu_sys::conceal(self.left - after, value);
        }
    }
    /// Take one word of options. The result tells whether `next` was the
    /// value of one.
    fn option(&mut self, word: Text, next: Option<&'static [u8]>) -> Result<bool> {
        if let Some(name) = word.strip_prefix(b"--") {
            let name = std::str::from_utf8(name).map_err(|_| Fault::Unknown)?;
            let expanded = name.strip_prefix("expand-");
            let (rule, on) = match table::long(expanded.unwrap_or(name)) {
                Some(rule) => (rule, true),
                None => {
                    let off = name.strip_prefix("no-").and_then(table::long);
                    (off.ok_or(Fault::Unknown)?, false)
                }
            };
            let plain = matches!(rule.takes, Takes::Switch | Takes::Fixed);
            // The original takes these two, and they ask for nothing.
            let idle = ["manual", "version"].contains(&rule.name);
            if !on && rule.takes != Takes::Switch && !idle {
                return Err(Fault::Fixed);
            }
            if plain {
                if expanded.is_some() {
                    return Err(Fault::Expansion);
                }
                if self.no {
                    return Err(Fault::Misused);
                }
                let on = on != name.contains("disable-ep");
                if rule.name == "ssl" && on {
                    console::warn(&format!(
                        "--{name} is an insecure option, consider --ssl-reqd instead"
                    ));
                }
                // In a file, the subject of a help that is over, and whatever follows these two.
                let taken = self.depth > 0 && on && (idle || rule.name == "help");
                return self.switch(rule, on, next).map(|()| taken);
            }
            let mut value = next.ok_or(Fault::Bare)?;
            // With variables too, whose names go with the rest. The original leaves all of it.
            self.hide(rule, value, 1);
            if expanded.is_some() {
                value = self
                    .variables
                    .expand(value)
                    .map_err(|_| Fault::Expansion)?
                    .leak();
            }
            return self.value(rule, value).map(|()| true);
        }
        let mut rest = &word[1..];
        if rest.is_empty() {
            return Err(Fault::Unknown);
        }
        let mut talk = 0;
        while let Some((&letter, tail)) = rest.split_first() {
            rest = tail;
            let rule = table::short(letter).ok_or(Fault::Unknown)?;
            if letter == b'v' {
                talk += 1;
                if talk > 1 {
                    trace::more(talk);
                    continue;
                }
            }
            if matches!(rule.takes, Takes::Switch | Takes::Fixed) {
                if rest.is_empty() && self.no {
                    return Err(Fault::Misused);
                }
                // As above. The original shows help only for the last letter.
                match letter {
                    b'V' | b'M' if self.depth > 0 => return Ok(true),
                    b'h' if self.depth > 0 && !rest.is_empty() => continue,
                    _ => {}
                }
                self.switch(rule, !table::negative(letter), next)?;
                if letter == b'h' {
                    return Ok(true);
                }
            } else if rest.is_empty() {
                let value = next.ok_or(Fault::Bare)?;
                self.hide(rule, value, 1);
                return self.value(rule, value).map(|()| true);
            } else {
                self.hide(rule, rest, 0);
                return self.value(rule, rest).map(|()| false);
            }
        }
        Ok(false)
    }

    fn keep(&mut self, rule: &'static Rule, value: Option<Text>, on: bool) {
        // These have lists of their own, which can be as long as that of the URLs.
        // Each transfer looks through this one many times.
        if ["output", "remote-name", "upload-file"].contains(&rule.name) {
            return;
        }
        let given = Given {
            name: rule.name,
            value,
            on,
        };
        if rule.global {
            self.global.push(given);
        } else {
            self.now.opts.list.push(given);
        }
    }
    /// Refuse two options that contradict each other.
    fn apart(&self, name: &str, other: &str, text: &str) -> Result<()> {
        let there = self.now.opts.find(other);
        let used = match (other, there) {
            ("clobber", there) => there.is_some_and(|given| !given.on),
            (_, there) => there.is_some_and(|given| given.on),
        };
        if name != other && used {
            console::detail(text);
            return Err(Fault::Misused);
        }
        Ok(())
    }

    fn switch(&mut self, rule: &'static Rule, on: bool, next: Option<Text>) -> Result<()> {
        let name = rule.name;
        if table::LACKING.contains(&name) && on {
            return Err(Fault::Lacking);
        }
        if table::GONE.contains(&name) {
            gone(name);
            return Ok(());
        }
        const ONE: &str = "You must select either --fail or --fail-with-body, not both.";
        const RESUME: &str = "--continue-at is mutually exclusive with";
        match name {
            "silent" => console::silent(on),
            "show-error" => console::show_error(on),
            "verbose" => {
                console::verbose(on);
                trace::verbose(on);
            }
            "trace-time" => trace::time(on),
            "trace-ids" => trace::ids(on),
            // The files of the original never show these, and go on after the help.
            "version" | "manual" if !on || self.depth > 0 => return Ok(()),
            "help" if self.depth > 0 => {
                super::help::show(name, next);
                return Ok(());
            }
            "help" | "version" | "manual" | "dump-ca-embed" => {
                super::help::show(name, next);
                return Err(Fault::Shown);
            }
            "fail" if on => self.apart(name, "fail-with-body", ONE)?,
            "fail-with-body" if on => self.apart(name, "fail", ONE)?,
            "clobber" if !on => {
                self.apart(name, "continue-at", &format!("{RESUME} --no-clobber"))?;
            }
            "remove-on-error" if on => {
                self.apart(name, "continue-at", &format!("{RESUME} --remove-on-error"))?;
            }
            "remote-name" if on => self.now.outputs.push(Output::Remote),
            // In a file, a "next" that nothing comes before has nothing to end.
            "next" if self.depth > 0 && self.now.urls.is_empty() => return Ok(()),
            "next" => {
                if self.now.urls.is_empty() {
                    console::detail("missing URL before --next");
                    return Err(Fault::Misused);
                }
                self.done.push(std::mem::take(&mut self.now));
                return Ok(());
            }
            _ => {}
        }
        self.keep(rule, None, on);
        Ok(())
    }

    fn value(&mut self, rule: &'static Rule, value: Text) -> Result<()> {
        let name = rule.name;
        if table::LACKING.contains(&name) {
            return Err(Fault::Lacking);
        }
        match rule.takes {
            Takes::Word | Takes::File if value.is_empty() && blank(name) => {
                return Err(Fault::Blank);
            }
            Takes::File if value.len() > 1 && value.starts_with(b"-") => {
                let value = shown(value);
                console::warn(&format!(
                    "The filename argument '{value}' looks like a flag."
                ));
            }
            Takes::Count => {
                let digits = value.strip_prefix(b"-");
                number(digits.unwrap_or(value)).ok_or(Fault::Improper)?;
                if digits.is_some() {
                    return Err(Fault::Negative);
                }
            }
            Takes::Seconds => {
                if !value.first().is_some_and(u8::is_ascii_digit) {
                    return Err(Fault::Improper);
                }
                // The original has this message for a point without a digit behind it too.
                let part = value.iter().position(|b| !b.is_ascii_digit());
                let part = part.and_then(|at| value[at..].strip_prefix(b"."));
                if part.is_some_and(|part| {
                    let end = part.iter().take_while(|b| b.is_ascii_digit()).count();
                    end == 0 || number(&part[..end]).is_none()
                }) {
                    return Err(Fault::Large);
                }
                super::transfer::duration(Some(value)).map_err(|_| Fault::Improper)?;
            }
            Takes::Size => size(value)
                .map_err(|unit| {
                    let what = if name == "limit-rate" { "rate" } else { name };
                    console::warn(&if unit {
                        format!("unsupported {what} unit. Use G, M, K or B")
                    } else {
                        format!("invalid number specified for {what}")
                    });
                    Fault::Misused
                })
                .map(drop)?,
            _ => {}
        }
        if table::GONE.contains(&name) {
            gone(name);
            if name == "krb" {
                // Only --libcurl tells of it.
                self.keep(rule, Some(value), true);
            }
            return Ok(());
        }
        const RESUME: &str = "--continue-at is mutually exclusive with";
        let mut value = value;
        match name {
            "config" => return self.include(value),
            "url" => {
                return self.address(value);
            }
            "output" => self.now.outputs.push(Output::File(value)),
            "upload-file" => self.now.uploads.push(value),
            "variable" => {
                return self.variables.set(value).map_err(|wrong| match wrong {
                    Wrong::Expansion => Fault::Expansion,
                    Wrong::Unread => Fault::Unread,
                });
            }
            "data" | "data-raw" | "data-ascii" | "data-binary" | "data-urlencode" | "json" => {
                self.data(name, value)?;
            }
            "url-query" => {
                let part = match value.strip_prefix(b"+") {
                    Some(text) => text.to_vec(),
                    None => {
                        let mut part = encoded(value)?;
                        super::transfer::lower_escapes(&mut part);
                        part
                    }
                };
                let query = self.now.opts.query.get_or_insert_default();
                if !query.is_empty() {
                    query.push(b'&');
                }
                query.extend(part);
            }
            "header" | "proxy-header" => {
                let file = value.strip_prefix(b"@");
                let text = file.map_or_else(|| Ok(value.to_vec()), load)?;
                let lines = text.split(|b| *b == b'\n').map(|line| {
                    let line = line.strip_suffix(b"\r").unwrap_or(line);
                    line.to_vec()
                });
                let lines = lines
                    .filter(|line| file.is_none() || !line.is_empty() && !line.starts_with(b"#"));
                let opts = &mut self.now.opts;
                if name == "header" {
                    opts.headers.extend(lines);
                } else {
                    opts.proxy_headers.extend(lines);
                }
            }
            "tlsauthtype" | "proxy-tlsauthtype" if value != b"SRP" => {
                return Err(Fault::Lacking);
            }
            "engine" if value == b"list" => {
                super::help::show(name, None);
                return Err(Fault::Shown);
            }
            "write-out" => {
                self.now.opts.format = Some(match value.strip_prefix(b"@") {
                    Some(file) => {
                        let mut text = load(file)?;
                        text.retain(|b| !matches!(b, b'\n' | b'\r' | 0));
                        text
                    }
                    None => value.to_vec(),
                });
            }
            "form" | "form-string" if !value.contains(&b'=') => {
                console::warn("Illegally formatted input field");
                return Err(Fault::Misused);
            }
            "form" if self.now.opts.typed.is_none() && super::form::typed(value) => {
                self.now.opts.typed = Some(read(b"-").map_err(|_| Fault::Unread)?);
            }
            "continue-at" => {
                if value != b"-" {
                    number(value).ok_or(Fault::Improper)?;
                }
                for (other, shown) in [
                    ("range", "--range"),
                    ("remove-on-error", "--remove-on-error"),
                    ("clobber", "--no-clobber"),
                ] {
                    self.apart(name, other, &format!("{RESUME} {shown}"))?;
                }
            }
            "range" => {
                self.apart(name, "continue-at", &format!("{RESUME} --range"))?;
                if value.iter().all(u8::is_ascii_digit) {
                    console::warn(
                        "A specified range MUST include at least one dash (-). \
                         Appending one for you",
                    );
                    value = [value, b"-"].concat().leak();
                } else if !value
                    .iter()
                    .all(|b| b.is_ascii_digit() || b"-,".contains(b))
                {
                    console::warn(
                        "Invalid character is found in given range. A specified range \
                         MUST have only digits in 'start'-'stop'. The server's response \
                         to this request is uncertain.",
                    );
                }
            }
            "stderr" => {
                if console::redirect(OsStr::from_bytes(value)).is_err() {
                    let value = shown(value);
                    console::warn(&format!("Warning: Failed to open {value}"));
                }
            }
            "trace" | "trace-ascii" => trace::file(name == "trace-ascii", value),
            "trace-config" => trace::config(value),
            "max-redirs" => {
                let digits = if value == b"-1" { b"1" } else { value };
                number(digits).ok_or(Fault::Improper)?;
            }
            "create-file-mode" => {
                let text = std::str::from_utf8(value).ok();
                let mode = text.and_then(|t| u32::from_str_radix(t, 8).ok());
                if mode.ok_or(Fault::Improper)? > 0o777 {
                    return Err(Fault::Large);
                }
            }
            "local-port" => {
                ports(value).ok_or(Fault::Misused)?;
            }
            "interface" => {
                super::origin::named(value).ok_or(Fault::Misused)?;
            }
            "ip-tos" => {
                if value.strip_prefix(b"-").and_then(number).is_some() {
                    return Err(Fault::Negative);
                }
                match super::origin::service(value).ok_or(Fault::Improper)? {
                    0..=255 => {}
                    _ => return Err(Fault::Large),
                }
            }
            "vlan-priority" if number(value).is_some_and(|n| n > 7) => return Err(Fault::Large),
            "tls-max"
                if !b"default 1.0 1.1 1.2 1.3"
                    .split(|b| *b == b' ')
                    .any(|v| v == value) =>
            {
                return Err(Fault::Misused);
            }
            "proto" | "proto-redir" => {
                for entry in value.split(|b| *b == b',').filter(|e| !e.is_empty()) {
                    let word = entry.trim_ascii();
                    let word = word.strip_prefix(b"-").unwrap_or(word);
                    let word = word.strip_prefix(b"=").unwrap_or(word);
                    let word = word.strip_prefix(b"+").unwrap_or(word);
                    let known = super::address::known(&word.to_ascii_lowercase());
                    if known.is_none() && !word.eq_ignore_ascii_case(b"all") {
                        let word = shown(word);
                        console::warn(&format!("unrecognized protocol '{word}'"));
                    }
                }
            }
            "proto-default" => {
                if super::address::known(value).is_none() {
                    return Err(Fault::Protocol);
                }
            }
            "upload-flags" if super::imap::flags(value).is_none() => {
                return Err(Fault::Unknown);
            }
            "hostpubmd5" if value.len() != 32 => return Err(Fault::Misused),
            "delegation" if !matches!(value, b"none" | b"policy" | b"always") => {
                let value = shown(value);
                let text = format!("unrecognized delegation method '{value}', using none");
                console::warn(&text);
            }
            "ftp-method" if !matches!(value, b"multicwd" | b"nocwd" | b"singlecwd") => {
                let value = shown(value);
                let text = format!("unrecognized ftp file method '{value}', using default");
                console::warn(&text);
            }
            "ftp-ssl-ccc-mode" if !matches!(value, b"active" | b"passive") => {
                let value = shown(value);
                let text = format!("unrecognized ftp CCC method '{value}', using default");
                console::warn(&text);
            }
            "rate" => {
                super::rate(value).map_err(|wrong| match wrong {
                    super::Rate::Number => Fault::Improper,
                    super::Rate::Negative => Fault::Negative,
                    super::Rate::Unit => Fault::Misused,
                })?;
            }
            _ => {}
        }
        self.keep(rule, Some(value), true);
        Ok(())
    }

    /// A URL, or @FILE for those of a file.
    fn address(&mut self, text: Text) -> Result<()> {
        if text.is_empty() {
            return Err(Fault::Blank);
        }
        if let Some(file) = text.strip_prefix(b"@") {
            return self.listed(file);
        }
        self.now.urls.push(Address {
            text,
            listed: false,
            names: self.now.opts.has("remote-name-all"),
        });
        Ok(())
    }
    /// The URLs of a file, one on each line.
    fn listed(&mut self, file: &[u8]) -> Result<()> {
        let text = read(file).map_err(|_| Fault::Unread)?.leak();
        for line in text.split(|b| *b == b'\n') {
            let text = line.trim_ascii();
            if !text.is_empty() && !text.starts_with(b"#") {
                self.now.urls.push(Address {
                    text,
                    listed: true,
                    names: true,
                });
            }
        }
        Ok(())
    }

    fn data(&mut self, name: &str, value: &[u8]) -> Result<()> {
        let part = match value.strip_prefix(b"@") {
            _ if name == "data-urlencode" => encoded(value)?,
            Some(file) if name != "data-raw" => {
                let mut bytes = load(file)?;
                if matches!(name, "data" | "data-ascii") {
                    bytes.retain(|b| !matches!(b, 0 | 10 | 13));
                }
                bytes
            }
            _ => value.to_vec(),
        };
        let data = Arc::make_mut(self.now.opts.data.get_or_insert_default());
        if data.is_empty() {
            *data = part;
            return Ok(());
        }
        if name != "json" {
            data.push(b'&');
        }
        data.extend(part);
        Ok(())
    }

    /// Take the options of a file, or of standard input for "-".
    fn include(&mut self, file: &[u8]) -> Result<()> {
        self.lines(file).map_err(|()| {
            console::detail(&format!("cannot read config from '{}'", shown(file)));
            Fault::Unread
        })
    }
    /// The same, up to the first mistake, which this tells.
    fn lines(&mut self, file: &[u8]) -> std::result::Result<(), ()> {
        if self.depth > 8 {
            return Err(());
        }
        let text = read(file).map_err(drop)?;
        let place = match file {
            b"-" => "<stdin>".into(),
            _ => shown(file),
        };
        self.depth += 1;
        for (at, line) in text.split(|b| *b == b'\n').enumerate() {
            let Some(config::Line {
                word,
                value,
                more,
                no,
            }) = config::option(line)
            else {
                continue;
            };
            let word: Text = word.leak();
            let next = value.map(|value| &*value.leak());
            let own = word.strip_prefix(b"--").filter(|_| !line.starts_with(b"-"));
            let own = shown(&masked(own.unwrap_or(word)));
            if more {
                console::warn(&format!(
                    "{place}:{}: warning: '{own}' uses unquoted whitespace",
                    at + 1
                ));
                console::warn("This may cause side-effects. Consider using double quotes?");
            }
            let value = next.filter(|value| !value.is_empty());
            let before = (self.now.urls.len(), self.now.opts.list.len());
            self.no = no;
            let taken = self.option(word, next);
            self.no = false;
            let result = match taken {
                // A value for a switch.
                Ok(false) if value.is_some() => Err(None),
                Ok(_) => self.single().map_err(|fault| {
                    // The transfers can go ahead without this line.
                    self.now.urls.truncate(before.0);
                    self.now.opts.list.truncate(before.1);
                    Some(fault)
                }),
                // The text is out, and a URL is still missing.
                Err(Fault::Shown) => Ok(()),
                Err(fault) => Err(Some(fault)),
            };
            if let Err(fault) = result {
                let text = fault.map_or("had unsupported trailing garbage", |fault| fault.text().1);
                console::detail(&format!("{place}:{}: '{own}' {text}", at + 1));
                return Err(());
            }
        }
        self.depth -= 1;
        Ok(())
    }
}

/// An option of a file without the password in the same word, as in "-uann:secret" and
/// "--user=ann:secret".
fn masked(word: &[u8]) -> Vec<u8> {
    let mark = word.iter().position(|b| matches!(b, b'=' | b':'));
    if let Some(at) = mark.filter(|_| word.starts_with(b"--")) {
        let name = &word[2..at];
        let name = name.strip_prefix(b"expand-").unwrap_or(name);
        let rule = std::str::from_utf8(name).ok().and_then(table::long);
        let mut word = word.to_vec();
        if rule.is_some_and(|rule| table::SECRET.contains(&rule.name)) {
            word[at + 1..].fill(b'*');
        }
        return word;
    }
    let letters = word
        .strip_prefix(b"-")
        .filter(|word| !word.starts_with(b"-"));
    let mut rules = letters.unwrap_or_default().iter().map(|b| table::short(*b));
    // The first option with a value takes the rest of the word.
    let takes = |rule: &Rule| !matches!(rule.takes, Takes::Switch | Takes::Fixed);
    let at = rules.position(|rule| rule.is_none_or(takes));
    let secret = |at: &usize| {
        table::short(word[at + 1]).is_some_and(|rule| table::SECRET.contains(&rule.name))
    };
    let mut word = word.to_vec();
    if let Some(at) = at.filter(secret) {
        word[at + 2..].fill(b'*');
    }
    word
}
fn shown(text: &[u8]) -> String {
    String::from_utf8_lossy(text).into_owned()
}
fn gone(name: &str) {
    if name != "krb" {
        let text = format!("--{name} is deprecated and has no function anymore");
        console::warn(&text);
    }
}
/// Whether an option for a file or a word refuses an empty one.
fn blank(name: &str) -> bool {
    !matches!(
        name,
        "cert" | "config" | "proxy-cert" | "proxy-key" | "stderr" | "upload-file"
    )
}

/// The bytes of a file, or of standard input for "-".
fn read(name: &[u8]) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    if name == b"-" {
        return io::stdin().read_to_end(&mut data).map(|_| data);
    }
    std::fs::read(OsStr::from_bytes(name))
}
/// The file that an option names after its "@".
fn load(name: &[u8]) -> Result<Vec<u8>> {
    read(name).map_err(|_| {
        console::detail(&format!("Failed to open {}", shown(name)));
        Fault::Unread
    })
}

/// "content", "=content", "name=content", "@file", or "name@file", with the
/// content as in a form.
fn encoded(raw: &[u8]) -> Result<Vec<u8>> {
    // An equals sign counts before an at sign, wherever they are.
    let place = |mark| raw.iter().position(|b| *b == mark);
    let mark = place(b'=').or_else(|| place(b'@'));
    let (name, content) = match mark {
        None => (&b""[..], raw.to_vec()),
        Some(at) if raw[at] == b'=' => (&raw[..at], raw[at + 1..].to_vec()),
        Some(at) => (&raw[..at], load(&raw[at + 1..])?),
    };
    let mut out = name.to_vec();
    if !name.is_empty() {
        out.push(b'=');
    }
    for piece in content.split_inclusive(|b| *b == b' ') {
        let (text, space) = match piece.strip_suffix(b" ") {
            Some(text) => (text, &b"+"[..]),
            None => (piece, &b""[..]),
        };
        out.extend(escape(text));
        out.extend(space);
    }
    Ok(out)
}

fn number(text: &[u8]) -> Option<u64> {
    let digits = text.iter().all(u8::is_ascii_digit);
    let text = std::str::from_utf8(text).ok().filter(|_| digits)?;
    text.parse().ok().filter(|n| *n <= i64::MAX as u64)
}

/// Bytes, as in "100k". An error tells whether the unit is at fault.
fn size(text: &[u8]) -> std::result::Result<u64, bool> {
    let end = text.iter().take_while(|b| b.is_ascii_digit()).count();
    let count = number(&text[..end]).filter(|_| end > 0).ok_or(false)?;
    let shift = match text[end..].to_ascii_lowercase().as_slice() {
        b"" | b"b" => 0,
        b"k" => 10,
        b"m" => 20,
        b"g" => 30,
        _ => return Err(true),
    };
    let bytes = count.checked_mul(1 << shift);
    bytes.filter(|n| *n <= i64::MAX as u64).ok_or(false)
}

/// The first and the last port of --local-port.
pub(crate) fn ports(text: &[u8]) -> Option<(u16, u16)> {
    let port = |text: &[u8]| std::str::from_utf8(text).ok()?.trim().parse::<u16>().ok();
    let (first, last) = split(text, b'-');
    let first = port(first)?;
    let last = if text.contains(&b'-') {
        port(last)?
    } else {
        first
    };
    (first <= last).then_some((first, last))
}

/// The options of a command line without its startup file.
#[cfg(test)]
pub(crate) fn sample(args: &[&str]) -> Options {
    let args = ["-q"].iter().chain(args).map(OsString::from);
    let args: Vec<_> = args.collect();
    let Ok(mut operations) = parse(&args) else {
        panic!("bad options")
    };
    operations.remove(0).opts
}

#[test]
fn each_next_starts_anew() {
    let args = "-q -v -sd a -o x u1 --no-location u2 --next -L -O u3 --max-time 2 --no-verbose";
    let args = args.split(' ').chain(["-H", "A: 1\nB: 2"]);
    let args: Vec<_> = args.map(OsString::from).collect();
    let Ok(all) = parse(&args) else {
        panic!("bad options")
    };
    let [one, two] = &all[..] else {
        panic!("{} operations", all.len())
    };
    assert_eq!((one.urls.len(), two.urls.len()), (2, 1));
    assert!(one.outputs == [Output::File(b"x")] && two.outputs == [Output::Remote]);
    assert!(one.opts.lacks("location") && two.opts.has("location"));
    assert!(!one.opts.has("verbose") && two.opts.has("silent"));
    assert_eq!(one.opts.data.as_ref().unwrap()[..], b"a"[..]);
    assert!(two.opts.data.is_none());
    assert_eq!(two.opts.get("max-time"), Some(&b"2"[..]));
    assert_eq!(two.opts.headers, [b"A: 1", b"B: 2"]);
    console::silent(false);
}

#[test]
fn a_message_tells_no_password() {
    for (word, want) in [
        ("-uann:secret", "-u**********"),
        ("-sSUann:x", "-sSU*****"),
        ("-u", "-u"),
        ("-o-u:x", "-o-u:x"),
        ("--user", "--user"),
        ("--user=ann:x", "--user=*****"),
        ("--proxy-user:a=x", "--proxy-user:***"),
        ("--expand-pass=x", "--expand-pass=*"),
        ("--url=ann:x", "--url=ann:x"),
        ("user", "user"),
        ("-", "-"),
    ] {
        assert_eq!(masked(word.as_bytes()), want.as_bytes());
    }
}

#[test]
fn wrong_options_end_the_command() {
    for (args, code) in [
        ("--bogus", 2),
        ("--max-time=3", 2),
        ("--no-max-time", 2),
        ("--no-no-buffer", 2),
        ("-m x", 2),
        ("--proto-default foo", 1),
        ("-K /none/there", 26),
        ("-d @/none/there", 26),
        ("--next u", 2),
        ("--limit-rate 1x", 2),
        ("--expand-silent", 2),
    ] {
        let args: Vec<_> = ["-qs"]
            .into_iter()
            .chain(args.split(' '))
            .map(OsString::from)
            .collect();
        assert!(
            matches!(parse(&args), Err(Stop::Failed(c)) if c == code),
            "{args:?}"
        );
    }
    console::silent(false);
}

#[test]
fn sizes_and_ports() {
    assert_eq!(size(b"3k"), Ok(3072));
    assert_eq!((size(b"x"), size(b"1x")), (Err(false), Err(true)));
    assert_eq!(ports(b"5-9"), Some((5, 9)));
    assert_eq!((ports(b"9-5"), ports(b"70000")), (None, None));
    let time = |text: &'static str| super::transfer::duration(Some(text.as_bytes()));
    for (text, millis) in [("10s", 10_000), ("1.5", 1500), ("1,5", 1000)] {
        assert_eq!(
            time(text),
            Ok(Some(std::time::Duration::from_millis(millis)))
        );
    }
    assert!(time("s").is_err());
}
