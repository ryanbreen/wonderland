//! The sudoers(5) grammar.
use super::{
    alias::{Aliases, Kind, Place},
    date,
    defaults::{restricts, seconds, Entry as Settings, Fault, Operator, Scope, Setting, NETGROUPS},
    load::Directive,
    rules::{
        Alias, Args, Command, Digest, Expression, Host, Item, Lost, Options, Runas, Spec, Tag,
        Tags, What, Who,
    },
    Defaults, Error, Kind as Does,
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    rc::Rc,
};

type Parsed<T> = Result<T, Fault>;
impl From<String> for Fault {
    fn from(why: String) -> Self {
        Self {
            kind: Does::Broken,
            why,
        }
    }
}
impl From<&str> for Fault {
    fn from(why: &str) -> Self {
        why.to_string().into()
    }
}
/// What this does not carry out, and what a policy may go on without.
fn lacking<T>(what: &str) -> Parsed<T> {
    Err(Fault {
        kind: Does::Lacking,
        why: format!("{what} not supported"),
    })
}
/// The same where the policy may not.
fn refused<T>(what: String) -> Parsed<T> {
    Err(Fault {
        kind: Does::Stop,
        why: format!("{what} is not supported"),
    })
}

/// Reads the files of an include directive into the same policy.
type Include<'a> = &'a mut dyn FnMut(Directive, &mut Draft) -> Parsed<()>;

/// A policy whose files are still being read.
#[derive(Default)]
pub struct Draft {
    pub settings: Vec<Settings>,
    pub specs: Vec<Spec>,
    pub lost: Vec<Lost>,
    pub aliases: Aliases,
    pub errors: Vec<Error>,
    /// Whether a host list has an address.
    pub addressed: bool,
    /// Each netgroup, and the mistake that it is if nobody knows it.
    pub grouped: Vec<(Vec<u8>, Error)>,
}

struct Parser<'a> {
    file: &'a Path,
    bytes: &'a [u8],
    at: usize,
    /// Whom this rule is for, once that is read, if no alias has to say it.
    users: Option<Vec<Item<Who>>>,
    /// The alias names of this entry, and where they stand.
    uses: Vec<(Kind, String, usize)>,
    /// The aliases that this entry defines.
    defined: Vec<(Kind, String)>,
    /// The settings of this entry that are left out, and why.
    left: Vec<(usize, Fault)>,
    /// Whether a host list has an address.
    addressed: bool,
    /// The netgroups of this entry, and where they stand.
    netgroups: Vec<(Vec<u8>, usize)>,
}

/// The options that a command can have, which are no names for an alias.
const OPTIONS: [&str; 10] = [
    "APPARMOR_PROFILE",
    "CHROOT",
    "CWD",
    "LIMITPRIVS",
    "NOTAFTER",
    "NOTBEFORE",
    "PRIVS",
    "ROLE",
    "TIMEOUT",
    "TYPE",
];
const ALIASES: [(&str, Kind); 5] = [
    ("User_Alias", Kind::User),
    ("Runas_Alias", Kind::Runas),
    ("Host_Alias", Kind::Host),
    ("Cmnd_Alias", Kind::Command),
    ("Cmd_Alias", Kind::Command),
];
/// The tag that a word names, and whether the word turns it on.
fn tag(word: &str) -> Option<(Tag, bool)> {
    let named = |&(tag, on, off, _)| match word {
        _ if word == on => Some((tag, true)),
        _ if word == off => Some((tag, false)),
        _ => None,
    };
    Tag::ALL.iter().find_map(named)
}

/// The tags and options that keep a caller from something.
const RESTRICTING: &[&str] = &[
    "APPARMOR_PROFILE",
    "CHROOT",
    "CWD",
    "INTERCEPT",
    "LIMITPRIVS",
    "LOG_INPUT",
    "LOG_OUTPUT",
    "MAIL",
    "NOEXEC",
    "NOFOLLOW",
    "NOSETENV",
    "NOTAFTER",
    "NOTBEFORE",
    "PASSWD",
    "PRIVS",
    "ROLE",
    "TIMEOUT",
    "TYPE",
    "sha224",
    "sha256",
    "sha384",
    "sha512",
];

/// Whether an entry is for aliases.
fn defines(entry: &[u8]) -> bool {
    let entry = entry.trim_ascii_start();
    let mut words = ALIASES.iter().map(|(word, _)| word.as_bytes());
    words.any(|word| entry.starts_with(word))
}

/// Whether the users of a rule are only groups whose database this does not read.
fn foreign(entry: &[u8]) -> bool {
    let users = entry.split(|&b| b == b'=').next().unwrap_or_default();
    users.split(|&b| b == b',').all(|member| {
        let member = member.trim_ascii();
        let member = member.strip_prefix(b"\"").unwrap_or(member);
        member.starts_with(b"%:")
    })
}

/// Where the text of an entry ends, and where the next one starts. A comment is
/// not part of the text, and it ends with its line, continued or not.
fn extent(bytes: &[u8]) -> (usize, usize) {
    let mut quoted = false;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'\n' => return (at, at + 1),
            b'\\' => at += 1,
            b'"' => quoted = !quoted,
            // In front of a digit it can be a user ID.
            b'#' if !quoted && !bytes.get(at + 1).is_some_and(u8::is_ascii_digit) => {
                let end = bytes[at..].iter().position(|&b| b == b'\n');
                return (at, end.map_or(bytes.len(), |end| at + end + 1));
            }
            _ => {}
        }
        at += 1;
    }
    (bytes.len(), bytes.len())
}

/// Whether a policy without this broken entry could let someone do more.
fn lifts(entry: &[u8]) -> bool {
    let entry = entry.trim_ascii_start();
    // What stands in the files of an include is not known.
    if entry.starts_with(b"@") || entry.starts_with(b"#include") {
        return true;
    }
    let entry = &entry[..extent(entry).0];
    // A rule that uses an alias without a definition refuses the policy.
    if defines(entry) {
        return false;
    }
    let settings = entry.starts_with(b"Defaults");
    let part = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let mut on = true;
    let mut at = 0;
    while let Some(&byte) = entry.get(at) {
        if !part(&byte) {
            on = match byte {
                b'!' => !on,
                b' ' | b'\t' => on,
                _ => true,
            };
            if byte == b'!' && !settings {
                return true;
            }
            at += 1;
            continue;
        }
        let end = entry[at..].iter().position(|b| !part(b));
        let end = end.map_or(entry.len(), |size| at + size);
        let word = String::from_utf8_lossy(&entry[at..end]);
        let adds = word == "env_keep" && entry[end..].trim_ascii_start().starts_with(b"+=");
        if settings && restricts(&word, on) && !adds
            || !settings && RESTRICTING.contains(&&word[..])
        {
            return true;
        }
        on = true;
        at = end;
    }
    false
}

/// Read the entries of one file. After an error, go on behind the entry. The
/// policy does without it, unless that could lift a restriction. `include` gets
/// each include directive at its place among the rules.
pub fn parse(file: &Path, bytes: &[u8], draft: &mut Draft, include: Include<'_>) {
    let mut parser = Parser {
        file,
        bytes,
        at: 0,
        users: None,
        uses: Vec::new(),
        defined: Vec::new(),
        left: Vec::new(),
        addressed: false,
        netgroups: Vec::new(),
    };
    while parser.at < bytes.len() {
        let start = parser.at;
        parser.users = None;
        let parsed = parser.entry(draft).and_then(|entry| match entry {
            Entry::Nothing => Ok(()),
            Entry::Rule(users, lists) => {
                let first = draft.specs.len();
                let lists = lists.into_iter().zip(first..);
                draft.specs.extend(lists.map(|((hosts, commands), place)| Spec {
                    users: users.clone(),
                    hosts,
                    commands,
                    file: file.to_owned(),
                    place,
                }));
                Ok(())
            }
            Entry::Include(directive) => {
                let next = std::mem::replace(&mut parser.at, start);
                let included = include(directive, draft);
                if included.is_ok() {
                    parser.at = next;
                }
                included
            }
        });
        let uses = std::mem::take(&mut parser.uses);
        let defined = std::mem::take(&mut parser.defined);
        let netgroups = std::mem::take(&mut parser.netgroups);
        if parsed.is_err() {
            parser.left.retain(|(_, fault)| fault.kind == Does::Stop);
        }
        for (at, Fault { kind, why }) in std::mem::take(&mut parser.left) {
            draft.errors.push(Error {
                kind,
                file: file.to_owned(),
                at: Some(parser.position(at)),
                why,
            });
        }
        let Err(Fault { mut kind, why }) = parsed else {
            for (kind, name, at) in uses {
                let place = parser.place(at);
                draft.aliases.uses.push((kind, name, place));
            }
            if netgroups.is_empty() {
                continue;
            }
            // Without the members of an alias, a rule means something else.
            let entry = &bytes[start..parser.at];
            let kind = if lifts(entry) || defines(entry) {
                Does::Stop
            } else {
                Does::Lacking
            };
            for (name, at) in netgroups {
                let error = Error {
                    kind,
                    file: file.to_owned(),
                    at: Some(parser.position(at)),
                    why: String::new(),
                };
                draft.grouped.push((name, error));
            }
            continue;
        };
        // An alias without some of its members would mean something else.
        for (kind, name) in defined {
            draft.aliases.forget(kind, &name);
        }
        let at = Some(parser.position(parser.at));
        parser.at += extent(&bytes[parser.at..]).1;
        let entry = &bytes[start..parser.at];
        let settings = entry.trim_ascii_start().starts_with(b"Defaults");
        let alias = defines(entry);
        if lifts(entry) {
            kind = Does::Stop;
        }
        // The rule that is lost could have asked its users for a password, say,
        // where one before it does not. One for a group without a database is
        // for nobody.
        let users = parser.users.take().map(Rc::new);
        let nobody = kind == Does::Lacking && users.is_none() && foreign(entry);
        if !nobody && !settings && !alias {
            draft.lost.push((draft.specs.len(), users));
        }
        draft.errors.push(Error {
            kind,
            file: file.to_owned(),
            at,
            why,
        });
    }
    draft.addressed |= parser.addressed;
}

/// A mask of 32 or 128 bits, as a number of bits or in the form of an address.
/// One without any bits is no mask but a slip, or another way to write ALL.
fn mask(address: IpAddr, text: &str) -> Option<IpAddr> {
    let bits = text
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse::<u32>().ok());
    Some(match (address, bits) {
        (IpAddr::V4(_), Some(bits)) => {
            let bits = bits.filter(|bits| (1..=32).contains(bits))?;
            Ipv4Addr::from(u32::MAX << (32 - bits)).into()
        }
        (IpAddr::V6(_), Some(bits)) => {
            let bits = bits.filter(|bits| (1..=128).contains(bits))?;
            Ipv6Addr::from(u128::MAX << (128 - bits)).into()
        }
        (IpAddr::V4(_), None) => text
            .parse()
            .ok()
            .filter(|mask: &Ipv4Addr| mask.to_bits() != 0)?
            .into(),
        (IpAddr::V6(_), None) => text
            .parse()
            .ok()
            .filter(|mask: &Ipv6Addr| mask.to_bits() != 0)?
            .into(),
    })
}

enum Entry {
    Nothing,
    /// The users, and the commands for each host list.
    Rule(Vec<Item<Who>>, Vec<(Vec<Item<Host>>, Vec<Command>)>),
    Include(Directive),
}

impl<'a> Parser<'a> {
    /// The line and column of an offset.
    fn position(&self, at: usize) -> (usize, usize) {
        let before = &self.bytes[..at.min(self.bytes.len())];
        let line = before.iter().filter(|&&b| b == b'\n').count();
        let start = before
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        (line + 1, before.len() - start + 1)
    }
    fn place(&self, at: usize) -> Place {
        Place {
            file: self.file.to_owned(),
            at: self.position(at),
        }
    }
    /// An alias, whose members come later.
    fn alias<T>(&mut self, kind: Kind, name: &[u8], at: usize) -> Alias<T> {
        let name = String::from_utf8_lossy(name).into_owned();
        self.uses.push((kind, name.clone(), at));
        Alias {
            name,
            members: Rc::default(),
        }
    }

    /// The next byte, behind any continued line end.
    fn peek(&mut self) -> Option<u8> {
        while self.bytes[self.at..].starts_with(b"\\\n") {
            self.at += 2;
        }
        self.bytes.get(self.at).copied()
    }
    fn next_is(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }
    fn blank(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.at += 1;
        }
    }
    /// Take `word` if a blank, or the end, follows it.
    fn keyword(&mut self, word: &str) -> bool {
        let rest = self.bytes[self.at..].strip_prefix(word.as_bytes());
        let found = rest.is_some_and(|rest| {
            matches!(rest.first(), None | Some(b' ' | b'\t' | b'\n')) || rest.starts_with(b"\\\n")
        });
        self.at += if found { word.len() } else { 0 };
        found
    }
    /// An entry ends with its line. A comment ends there too, continued or not.
    fn end(&mut self) -> Parsed<()> {
        self.blank();
        match self.peek() {
            // The line that this one goes on in is not there, as in a file that lost its end.
            None if self.bytes.ends_with(b"\\\n") => {
                self.at -= 2;
                Err("syntax error: nothing follows the backslash".into())
            }
            None => Ok(()),
            Some(b'\n') => {
                self.at += 1;
                Ok(())
            }
            // That is a user ID and no comment, and it has no place here.
            Some(b'#') if self.bytes.get(self.at + 1).is_some_and(u8::is_ascii_digit) => {
                Err("syntax error: a user ID was not expected".into())
            }
            Some(b'#') => {
                let rest = &self.bytes[self.at..];
                let end = rest.iter().position(|&b| b == b'\n');
                self.at += end.map_or(rest.len(), |i| i + 1);
                Ok(())
            }
            Some(_) => Err("syntax error: unexpected text".into()),
        }
    }

    fn entry(&mut self, draft: &mut Draft) -> Parsed<Entry> {
        self.blank();
        match self.peek() {
            None => return Ok(Entry::Nothing),
            Some(b'\n') => return self.end().map(|()| Entry::Nothing),
            Some(mark @ (b'#' | b'@')) => {
                self.at += 1;
                let directory = self.keyword("includedir");
                if directory || self.keyword("include") {
                    let path = self.include_path()?;
                    self.end()?;
                    return Ok(Entry::Include(Directive { path, directory }));
                }
                self.at -= 1;
                if mark == b'@' {
                    return Err("syntax error: unknown directive".into());
                }
                if !self.bytes.get(self.at + 1).is_some_and(u8::is_ascii_digit) {
                    return self.end().map(|()| Entry::Nothing);
                }
            }
            Some(_) => {}
        }
        if let Some(scope) = self.scope()? {
            let early = !matches!(scope, Scope::Runas(_) | Scope::Command(_));
            let settings = self.settings(early)?;
            self.end()?;
            if !settings.is_empty() {
                draft.settings.push(Settings { scope, settings });
            }
            return Ok(Entry::Nothing);
        }
        if let Some(&(_, kind)) = ALIASES.iter().find(|(word, _)| self.keyword(word)) {
            self.define(kind, &mut draft.aliases)?;
            return self.end().map(|()| Entry::Nothing);
        }
        let users = self.list(|p| p.who(Kind::User))?;
        let named = |item: &Item<Who>| !matches!(item.value, Who::Alias(_));
        self.users = Some(users.clone()).filter(|users| users.iter().all(named));
        let mut lists = Vec::new();
        loop {
            let hosts = self.list(Self::host)?;
            if !self.next_is(b'=') {
                return Err("syntax error: '=' was expected".into());
            }
            lists.push((hosts, self.commands()?));
            if !self.next_is(b':') {
                break;
            }
        }
        self.end()?;
        Ok(Entry::Rule(users, lists))
    }

    /// `Defaults`, and what a mark behind it limits the entry to.
    fn scope(&mut self) -> Parsed<Option<Scope>> {
        if self.keyword("Defaults") {
            return Ok(Some(Scope::All));
        }
        let mark = self.bytes[self.at..].strip_prefix(b"Defaults");
        let mark = mark.and_then(|rest| rest.first()).copied();
        if !matches!(mark, Some(b'@' | b':' | b'>' | b'!')) {
            return Ok(None);
        }
        self.at += b"Defaults@".len();
        let scope = match mark {
            Some(b'@') => Scope::Host(self.list(Self::host)?),
            Some(b':') => Scope::User(self.list(|p| p.who(Kind::User))?),
            Some(b'>') => Scope::Runas(self.list(|p| p.who(Kind::Runas))?),
            _ => Scope::Command(self.list(|p| p.command(false))?),
        };
        // `Defaults:al!authenticate` has no setting.
        if !matches!(self.peek(), None | Some(b'\n'))
            && !matches!(self.bytes[self.at - 1], b' ' | b'\t' | b'\n')
        {
            self.at += usize::from(self.peek() == Some(b'!'));
            return Err("syntax error: a blank was expected".into());
        }
        Ok(Some(scope))
    }

    /// `NAME = MEMBER, ...`, and more of them, each behind a `:`.
    fn define(&mut self, kind: Kind, aliases: &mut Aliases) -> Parsed<()> {
        loop {
            self.blank();
            let start = self.at;
            let name = self.word();
            let reserved = name == "ALL" || OPTIONS.contains(&&name[..]);
            if !alias(name.as_bytes()) || reserved {
                self.at = start;
                return Err(if reserved {
                    format!("syntax error, reserved word {name} used as an alias name").into()
                } else {
                    "syntax error: the name of an alias was expected".into()
                });
            }
            self.blank();
            if !self.next_is(b'=') {
                return Err("syntax error: '=' was expected".into());
            }
            let place = self.place(start);
            let own = name.clone();
            match kind {
                Kind::User => {
                    let members = self.list(|p| p.who(kind))?;
                    aliases.users.define(name, members, place)
                }
                Kind::Runas => {
                    let members = self.list(|p| p.who(kind))?;
                    aliases.runas.define(name, members, place)
                }
                Kind::Host => {
                    let members = self.list(Self::host)?;
                    aliases.hosts.define(name, members, place)
                }
                Kind::Command => {
                    let members = self.items(Self::item)?;
                    aliases.commands.define(name, members, place)
                }
            }
            .map_err(|why| {
                self.at = start;
                Fault {
                    kind: Does::Stop,
                    why,
                }
            })?;
            self.defined.push((kind, own));
            if !self.next_is(b':') {
                return Ok(());
            }
        }
    }

    fn include_path(&mut self) -> Parsed<Vec<u8>> {
        self.blank();
        let path = if self.next_is(b'"') {
            self.quoted(false)?
        } else {
            let mut path = Vec::new();
            while let Some(byte) = self.peek() {
                match byte {
                    b' ' | b'\t' | b'\n' => break,
                    b'\\' => path.push(self.escaped()?),
                    _ => {
                        path.push(byte);
                        self.at += 1;
                    }
                }
            }
            path
        };
        if path.is_empty() {
            return Err("syntax error: an include needs a path".into());
        }
        Ok(path)
    }

    /// The byte behind a backslash.
    fn escaped(&mut self) -> Parsed<u8> {
        let byte = self.bytes.get(self.at + 1).copied();
        let byte = byte.ok_or("syntax error: nothing follows the backslash")?;
        self.at += 2;
        Ok(byte)
    }
    /// In a name, `\xHH` is the byte with that number.
    fn numbered(&mut self) -> Option<u8> {
        let hex = |byte: u8| char::from(byte).to_digit(16).map(|digit| digit as u8);
        let Some(&[b'\\', b'x', high, low]) = self.bytes.get(self.at..self.at + 4) else {
            return None;
        };
        let byte = hex(high)? << 4 | hex(low)?;
        self.at += 4;
        Some(byte)
    }
    /// The rest of a quoted string, in which a backslash is one, except in front
    /// of a quote.
    fn quoted(&mut self, name: bool) -> Parsed<Vec<u8>> {
        let mut text = Vec::new();
        loop {
            match self.peek() {
                None | Some(b'\n') => return Err("syntax error: unclosed quote".into()),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(text);
                }
                Some(byte) => {
                    if name {
                        if let Some(byte) = self.numbered() {
                            text.push(byte);
                            continue;
                        }
                    }
                    let quote = self.bytes[self.at..].starts_with(b"\\\"");
                    self.at += 1 + usize::from(quote);
                    text.push(if quote { b'"' } else { byte });
                }
            }
        }
    }

    /// The settings of an entry, which counts early if it is not for a target or a
    /// command.
    fn settings(&mut self, early: bool) -> Parsed<Vec<Setting>> {
        let mut settings = Vec::new();
        loop {
            self.blank();
            let mut on = true;
            while self.next_is(b'!') {
                on = !on;
                self.blank();
            }
            let start = self.at;
            let mut name = String::new();
            while let Some(byte) = self.peek().filter(|b| b.is_ascii_lowercase() || *b == b'_') {
                name.push(byte.into());
                self.at += 1;
            }
            if name.is_empty() {
                return Err("syntax error: a Defaults setting was expected".into());
            }
            self.blank();
            let operator = match self.peek() {
                Some(b'=') => Some(Operator::Set),
                Some(b'+') => Some(Operator::Add),
                Some(b'-') => Some(Operator::Remove),
                _ => None,
            };
            let mut value = None;
            // Where the original puts what is wrong.
            let mut place = if on { start + name.len() } else { start };
            if let Some(operator) = operator {
                self.at += usize::from(operator != Operator::Set);
                if !on || self.peek() != Some(b'=') {
                    return Err("syntax error: '=' was not expected".into());
                }
                self.at += 1;
                self.blank();
                place = self.at;
                value = Some((operator, self.value()?));
            }
            let setting = Setting { name, on, value };
            let taken = match NETGROUPS.contains(&&setting.name[..]) && !early {
                true => refused(format!("\"{}\" for a target or a command", setting.name)),
                false => Defaults::default().apply(&setting),
            };
            match taken {
                Ok(()) => settings.push(setting),
                Err(fault) => self.left.push((place, fault)),
            }
            self.blank();
            if !self.next_is(b',') {
                return Ok(settings);
            }
        }
    }
    fn value(&mut self) -> Parsed<Vec<u8>> {
        if self.next_is(b'"') {
            let value = self.quoted(false)?;
            if value.is_empty() {
                return Err("empty string".into());
            }
            return Ok(value);
        }
        let mut value = Vec::new();
        while let Some(byte) = self.peek() {
            match byte {
                b' ' | b'\t' | b'\n' | b',' | b'#' => break,
                b'\\' => value.push(self.escaped()?),
                b'"' => return Err("syntax error: a quote within a value".into()),
                b'=' => return Err("syntax error: '=' was not expected".into()),
                _ => {
                    value.push(byte);
                    self.at += 1;
                }
            }
        }
        if value.is_empty() {
            return Err("syntax error: a value was expected".into());
        }
        Ok(value)
    }

    /// One or more members, separated by commas.
    fn list<T>(&mut self, mut member: impl FnMut(&mut Self) -> Parsed<T>) -> Parsed<Vec<Item<T>>> {
        self.items(|p| {
            let negated = p.negation();
            let value = member(p)?;
            Ok(Item { negated, value })
        })
    }
    fn items<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Parsed<Item<T>>,
    ) -> Parsed<Vec<Item<T>>> {
        let mut items = Vec::new();
        loop {
            items.push(item(self)?);
            self.blank();
            if !self.next_is(b',') {
                return Ok(items);
            }
        }
    }
    fn negation(&mut self) -> bool {
        let mut negated = false;
        self.blank();
        while self.next_is(b'!') {
            negated = !negated;
            self.blank();
        }
        negated
    }

    /// A name, up to a byte with a meaning of its own.
    fn name(&mut self) -> Parsed<Vec<u8>> {
        let mut name = Vec::new();
        while let Some(byte) = self.peek() {
            match byte {
                b' ' | b'\t' | b'\n' | b',' | b':' | b'=' | b'(' | b')' | b'!' | b'"' | b'#' => {
                    break
                }
                b'\\' => {
                    let numbered = self.numbered();
                    name.push(numbered.map_or_else(|| self.escaped(), Ok)?);
                }
                b'>' => return Err("syntax error: '>' was not expected".into()),
                _ => {
                    name.push(byte);
                    self.at += 1;
                }
            }
        }
        if name.is_empty() {
            return Err("syntax error: a name was expected".into());
        }
        Ok(name)
    }
    fn id(&mut self) -> Parsed<u32> {
        let name = self.name()?;
        let text = std::str::from_utf8(&name).ok();
        // The highest number means "no ID" to the system calls.
        text.filter(|text| text.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|text| text.parse().ok())
            .filter(|&id| id != u32::MAX)
            .ok_or_else(|| "syntax error: a numeric ID was expected".into())
    }
    fn who(&mut self, kind: Kind) -> Parsed<Who> {
        self.who_or_group(kind, false)
    }
    /// `group` is for the group list of a runas list, where `%` has no place.
    fn who_or_group(&mut self, kind: Kind, group: bool) -> Parsed<Who> {
        let start = self.at;
        let who = if self.next_is(b'"') {
            self.quoted(true).and_then(|text| {
                // Quotes hold the prefix too.
                let mut inner = Parser {
                    users: None,
                    file: self.file,
                    bytes: &text,
                    at: 0,
                    uses: Vec::new(),
                    defined: Vec::new(),
                    left: Vec::new(),
                    addressed: false,
                    netgroups: Vec::new(),
                };
                let who = inner.who_text(kind, group, true)?;
                if inner.at < text.len() {
                    return Err("syntax error: a name was expected".into());
                }
                Ok(who)
            })
        } else {
            self.who_text(kind, group, false)
        };
        match &who {
            Ok(Who::Netgroup(name)) => self.netgroups.push((name.clone(), start)),
            Ok(_) => {}
            Err(_) => self.at = start,
        }
        who
    }
    fn who_text(&mut self, kind: Kind, plain: bool, quoted: bool) -> Parsed<Who> {
        let start = self.at;
        let rest = |p: &mut Self| {
            if !quoted {
                return p.name();
            }
            let name = p.bytes[p.at..].to_vec();
            p.at = p.bytes.len();
            Some(name)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| "syntax error: a name was expected".into())
        };
        let group = !plain && self.next_is(b'%');
        if self.next_is(b'#') {
            let id = self.id()?;
            return Ok(if group { Who::GroupId(id) } else { Who::Id(id) });
        }
        match self.peek() {
            Some(b'+') if plain => return Err("syntax error: a runas group has no '+'".into()),
            Some(b'+') if !group => {
                self.at += 1;
                return rest(self).map(Who::Netgroup).map_err(|_| "empty netgroup".into());
            }
            Some(b':') if group => {
                self.at += 1;
                self.next_is(b'#');
                rest(self)?;
                return lacking("groups of other databases are");
            }
            Some(b'%') if plain => return Err("syntax error: a runas group has no '%'".into()),
            _ => {}
        }
        let from = self.at;
        let name = rest(self)?;
        if group {
            return Ok(Who::Group(name));
        }
        let own = &self.bytes[from..self.at];
        let address = own.split(|b| *b == b'/').next().unwrap_or_default();
        let address = String::from_utf8_lossy(address).parse::<std::net::Ipv4Addr>();
        if !quoted && (own.starts_with(b"/") || address.is_ok()) {
            self.at = from;
            return Err("syntax error: a name was expected".into());
        }
        if name == b"ALL" && !quoted {
            return Ok(Who::All);
        }
        if !quoted && alias(&name) {
            return Ok(Who::Alias(self.alias(kind, &name, start)));
        }
        Ok(Who::Name(name))
    }

    fn host(&mut self) -> Parsed<Host> {
        let start = self.at;
        if let Some(address) = self.address()? {
            self.addressed = true;
            return Ok(address);
        }
        if self.peek() == Some(b'%') {
            return Err("syntax error: a host was expected".into());
        }
        let quoted = self.next_is(b'"');
        let name = if quoted {
            self.quoted(false)?
        } else {
            self.name()?
        };
        if let Some(name) = name.strip_prefix(b"+") {
            if name.is_empty() {
                self.at = start;
                return Err("empty netgroup".into());
            }
            self.netgroups.push((name.to_vec(), start));
            return Ok(Host::Netgroup(name.to_vec()));
        }
        Ok(match &name[..] {
            b"ALL" if !quoted => Host::All,
            _ if !quoted && alias(&name) => Host::Alias(self.alias(Kind::Host, &name, start)),
            _ => Host::Name(name),
        })
    }

    /// An IP address, and its mask if it has one. In an IPv6 address the
    /// colons do not end the host's name.
    fn address(&mut self) -> Parsed<Option<Host>> {
        let run = |text: &[u8], takes: fn(u8) -> bool| {
            let end = text.iter().position(|&b| !takes(b)).unwrap_or(text.len());
            String::from_utf8_lossy(&text[..end]).into_owned()
        };
        let six: fn(u8) -> bool = |b| b.is_ascii_hexdigit() || b == b':' || b == b'.';
        let four: fn(u8) -> bool = |b| b.is_ascii_alphanumeric() || b"._-/".contains(&b);
        let rest = &self.bytes[self.at..];
        let mut text = run(rest, six);
        if text.bytes().filter(|&b| b == b':').count() > 1 {
            if let Some(tail) = rest[text.len()..].strip_prefix(b"/") {
                text = format!("{text}/{}", run(tail, six));
            }
        } else {
            text = run(rest, four);
            let digits = text.bytes().all(|b| b.is_ascii_digit() || b == b'.');
            let more = matches!(rest.get(text.len()), Some(b'*' | b'?' | b'[' | b'\\'));
            if text.is_empty() || more || !(digits || text.contains('/')) {
                return Ok(None);
            }
        }
        let (address, bits) = match text.split_once('/') {
            Some((address, bits)) => (address, Some(bits)),
            None => (&text[..], None),
        };
        // A command behind a name that is no tag, as in `NOPASWD: /bin/ls`.
        if text.starts_with('/') {
            return Err("syntax error: a host was expected".into());
        }
        let wrong = || "the host address is not correct".to_string();
        let address: IpAddr = address.parse().map_err(|_| wrong())?;
        let bits = bits
            .map(|bits| mask(address, bits).ok_or_else(wrong))
            .transpose()?;
        self.at += text.len();
        Ok(Some(Host::Address(address, bits)))
    }

    fn commands(&mut self) -> Parsed<Vec<Command>> {
        let mut commands = Vec::new();
        let mut runas = None;
        let mut options = Rc::new(Options::default());
        let mut tags = Tags::default();
        loop {
            self.blank();
            if self.next_is(b'(') {
                runas = Some(Rc::new(self.runas()?));
            }
            while let Some((word, start)) = self.word_before(b'=') {
                self.option(Rc::make_mut(&mut options), &word, start)?;
            }
            // An alias can stand before a colon too.
            while let Some((word, start)) = self.word_before(b':') {
                let Some((tag, on)) = tag(&word) else {
                    self.at = start;
                    break;
                };
                // Its opposite says what is so in any case, and is taken.
                if on && tag == Tag::Intercept {
                    self.at = start;
                    return refused(format!("the tag {word}"));
                }
                tags.set(tag, on);
            }
            let Item { negated, value } = self.item()?;
            commands.push(Command {
                runas: runas.clone(),
                options: options.clone(),
                tags,
                negated,
                what: value,
            });
            self.blank();
            if !self.next_is(b',') {
                return Ok(commands);
            }
        }
    }
    /// A word in front of this mark, and where it starts. Otherwise nothing is
    /// taken.
    fn word_before(&mut self, mark: u8) -> Option<(String, usize)> {
        self.blank();
        let start = self.at;
        let word = self.word();
        self.blank();
        if !word.is_empty() && self.next_is(mark) {
            return Some((word, start));
        }
        self.at = start;
        None
    }
    /// The value of an option.
    fn option(&mut self, options: &mut Options, word: &str, start: usize) -> Parsed<()> {
        self.blank();
        let at = self.at;
        let value = if self.next_is(b'"') {
            self.quoted(false)?
        } else {
            let ends = |b: u8| b.is_ascii_whitespace() || b",:=#()!\"".contains(&b);
            let mut value = Vec::new();
            while let Some(byte) = self.peek().filter(|&b| !ends(b)) {
                if byte == b'\\' {
                    value.push(self.escaped()?);
                } else {
                    value.push(byte);
                    self.at += 1;
                }
            }
            value
        };
        let text = String::from_utf8_lossy(&value);
        let end = std::mem::replace(&mut self.at, at);
        let place = matches!(value.first(), Some(b'/' | b'~')) || value == b"*";
        match word {
            "CWD" if place => options.cwd = Some(value),
            "CHROOT" if place => options.chroot = Some(value),
            "CWD" | "CHROOT" => {
                return Err(
                    format!("values for \"{word}\" must start with a '/', '~', or '*'").into(),
                );
            }
            "TIMEOUT" => {
                options.timeout = Some(seconds(&text).ok_or("invalid timeout value")?);
            }
            "NOTBEFORE" => {
                options.not_before = Some(date::read(&text).ok_or("invalid notbefore value")?);
            }
            "NOTAFTER" => {
                options.not_after = Some(date::read(&text).ok_or("invalid notafter value")?);
            }
            "APPARMOR_PROFILE" | "LIMITPRIVS" | "PRIVS" | "ROLE" | "TYPE" => {
                self.at = start;
                return refused(format!("the option {word}"));
            }
            _ => {
                self.at = start;
                return Err("syntax error: a command was expected".into());
            }
        }
        self.at = end;
        Ok(())
    }

    /// One command of a list, with its digests and its negation.
    fn item(&mut self) -> Parsed<Item<What>> {
        let mut digests = Vec::new();
        let mut wrong = false;
        let first = loop {
            let Some((name, start)) = self.word_before(b':') else {
                if digests.is_empty() {
                    break self.at;
                }
                return Err("syntax error: a digest was expected".into());
            };
            let size = match &name[..] {
                "sha224" => 28,
                "sha256" => 32,
                "sha384" => 48,
                "sha512" => 64,
                _ => {
                    self.at = start;
                    break start;
                }
            };
            self.blank();
            let mut text = String::new();
            while let Some(byte) = self
                .peek()
                .filter(|b| b.is_ascii_alphanumeric() || b"+/=".contains(b))
            {
                text.push(byte.into());
                self.at += 1;
            }
            let bytes = digest(&text).filter(|bytes| bytes.len() == size);
            wrong |= bytes.is_none();
            let bytes = bytes.unwrap_or_default();
            digests.push(Digest { name, text, bytes });
            self.blank();
            if !self.next_is(b',') {
                break start;
            }
        };
        let negated = self.negation();
        let mut value = self.command(true)?;
        if wrong {
            return Err("syntax error: a digest is not correct".into());
        }
        if !digests.is_empty() {
            if !matches!(value, What::All | What::Path(..) | What::Match(..)) {
                self.at = first;
                return Err("a digest requires a path name".into());
            }
            value = What::Digest(Rc::new(digests), Box::new(value));
        }
        Ok(Item { negated, value })
    }

    /// A tag, an option, a digest, or a reserved word.
    fn word(&mut self) -> String {
        let mut word = String::new();
        while let Some(byte) = self
            .peek()
            .filter(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            word.push(byte.into());
            self.at += 1;
        }
        word
    }
    fn runas(&mut self) -> Parsed<Runas> {
        let mut runas = Runas::default();
        self.blank();
        if !matches!(self.peek(), Some(b':' | b')')) {
            runas.users = self.list(|p| p.who(Kind::Runas))?;
        }
        self.blank();
        if self.next_is(b':') {
            self.blank();
            if self.peek() != Some(b')') || !runas.users.is_empty() {
                runas.groups = self.list(|p| p.who_or_group(Kind::Runas, true))?;
            }
        }
        self.blank();
        if !self.next_is(b')') {
            return Err("syntax error: ')' was expected".into());
        }
        Ok(runas)
    }

    /// A Defaults entry for a command has no room for `arguments`.
    fn command(&mut self, arguments: bool) -> Parsed<What> {
        let start = self.at;
        const WANTED: &str = "syntax error: an absolute path or ALL was expected";
        if self.peek() == Some(b'^') {
            let path = self.expression(true)?.ok_or(WANTED)?;
            let args = if arguments {
                self.arguments()?
            } else {
                Args::Any
            };
            return Ok(What::Match(path, args));
        }
        if self.peek() != Some(b'/') {
            let word = self.word();
            if self.peek() == Some(b'/') {
                self.at = start;
                return Err(WANTED.into());
            }
            if word == "ALL" {
                return Ok(What::All);
            }
            if alias(word.as_bytes()) {
                return Ok(What::Alias(self.alias(
                    Kind::Command,
                    word.as_bytes(),
                    start,
                )));
            }
            if word == "sudoedit" {
                return self.edit(arguments);
            }
            if word == "list" {
                return Ok(What::List);
            }
            self.at = start;
            return Err(WANTED.into());
        }
        let path = self.pattern(b",:=# \t").map_err(|_| {
            self.at = start;
            WANTED
        })?;
        if path == b"/" || self.bytes[start..].starts_with(b"/=") {
            self.at = start;
            return Err(WANTED.into());
        }
        // The first `=` is within a name, or a backslash stands in front of it.
        let first = (start..self.at).find(|&at| {
            self.bytes[at] == b'=' && self.bytes[at - 1] != b'\\'
        });
        if let Some(at) = first {
            let next = self.bytes.get(at + 1);
            let within = next.is_some_and(|b| !b" \t\n,:#\\".contains(b));
            if !arguments || !within || self.bytes[at - 1] == b'/' {
                self.at = at;
                return Err("syntax error: '=' was not expected".into());
            }
        }
        if path.len() >= LONGEST {
            return Err("command too long".into());
        }
        // As in the original, the path of sudoedit is its name.
        if path.ends_with(b"/sudoedit") {
            return self.edit(arguments);
        }
        if !arguments {
            return Ok(What::Path(path, Args::Any));
        }
        self.blank();
        let start = self.at;
        let args = self.arguments()?;
        if path.ends_with(b"/") && args != Args::Any {
            self.at = start;
            return Err("syntax error: a directory takes no arguments".into());
        }
        Ok(What::Path(path, args))
    }
    /// The files behind `sudoedit`.
    fn edit(&mut self, arguments: bool) -> Parsed<What> {
        if !arguments {
            return Ok(What::Edit(None));
        }
        self.blank();
        Ok(match self.expression(false)? {
            Some(own) => What::EditMatch(own),
            None => What::Edit(self.patterns()?),
        })
    }
    /// What a rule says about arguments.
    fn arguments(&mut self) -> Parsed<Args> {
        self.blank();
        if let Some(own) = self.expression(false)? {
            return Ok(Args::Match(own));
        }
        Ok(match self.patterns()? {
            None => Args::Any,
            Some(args) if args.is_empty() => Args::None,
            Some(args) => Args::Like(args.join(&b' ')),
        })
    }
    /// A regular expression, from a `^` to a `$` with nothing behind it.
    /// Everything between them belongs to it, and in one for a path no blank does.
    fn expression(&mut self, path: bool) -> Parsed<Option<Expression>> {
        if self.peek() != Some(b'^') {
            return Ok(None);
        }
        let start = self.at;
        let mut text = Vec::new();
        loop {
            let byte = self.peek();
            match byte {
                None | Some(b'\n' | b'#') => {}
                Some(b' ' | b'\t') if path => {}
                Some(byte) => {
                    text.push(byte);
                    self.at += 1;
                    match byte {
                        b'\\' => {
                            text.extend(self.peek().filter(|&b| b != b'\n'));
                            self.at += usize::from(self.peek().is_some_and(|b| b != b'\n'));
                        }
                        b'$' if matches!(
                            self.peek(),
                            None | Some(b' ' | b'\t' | b'\n' | b',' | b':' | b'#')
                        ) =>
                        {
                            return match Expression::new(text, self.place(start)) {
                                Ok(own) => Ok(Some(own)),
                                Err(why) => {
                                    self.at = start;
                                    Err(why.into())
                                }
                            };
                        }
                        _ => {}
                    }
                    continue;
                }
            }
            if path {
                self.at = start;
                return Ok(None);
            }
            return Err("unterminated regular expression".into());
        }
    }
    /// The patterns behind a command. `""` alone stands for no argument.
    fn patterns(&mut self) -> Parsed<Option<Vec<Vec<u8>>>> {
        let mut args: Option<Vec<Vec<u8>>> = None;
        let mut quotes = false;
        loop {
            self.blank();
            if matches!(self.peek(), None | Some(b'\n' | b'#' | b',' | b':')) {
                break;
            }
            let start = self.at;
            let word = self.pattern(b",:=# \t\\*?[]!^")?;
            if word == b"=" && self.bytes[start] == b'=' {
                self.at = start;
                return Err("syntax error: '=' was not expected".into());
            }
            quotes = args.is_none() && self.bytes[start..self.at] == *b"\"\"";
            args.get_or_insert_with(Vec::new).push(word);
        }
        Ok(if quotes { Some(Vec::new()) } else { args })
    }
    /// One word of a command, in which a backslash stands only in front of the
    /// `special` characters. Those that this grammar needs end here. The matcher
    /// gets the others.
    fn pattern(&mut self, special: &[u8]) -> Parsed<Vec<u8>> {
        let start = self.at;
        let mut word = Vec::new();
        while let Some(byte) = self.peek() {
            match byte {
                b' ' | b'\t' | b'\n' | b',' | b':' | b'#' => break,
                b'\\' => {
                    let next = self.bytes.get(self.at + 1);
                    if next.is_none_or(|b| !special.contains(b)) {
                        return Err("syntax error: a backslash was not expected".into());
                    }
                    let byte = self.escaped()?;
                    if !b",:=#\\ \t".contains(&byte) {
                        word.push(b'\\');
                    }
                    word.push(byte);
                }
                _ => {
                    word.push(byte);
                    self.at += 1;
                }
            }
        }
        if self.at == start {
            return Err("syntax error: a command was expected".into());
        }
        Ok(word)
    }
}

/// No path that the system takes is as long as this.
const LONGEST: usize = 4096;
/// The bytes of a digest in hexadecimal or in base64.
fn digest(text: &str) -> Option<Vec<u8>> {
    let hex: Option<Vec<u8>> = (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect();
    // Base64 uses more letters, so its text is not taken for hexadecimal.
    if let Some(hex) = hex.filter(|hex| [28, 32, 48, 64].contains(&hex.len())) {
        return Some(hex);
    }
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::new();
    let (mut bits, mut held) = (0u32, 0);
    for letter in text.trim_end_matches('=').bytes() {
        let value = LETTERS.iter().position(|&own| own == letter)?;
        bits = bits << 6 | value as u32;
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push((bits >> held) as u8);
            bits &= (1 << held) - 1;
        }
    }
    Some(bytes)
}

/// Whether a name has the form of an alias.
fn alias(name: &[u8]) -> bool {
    name.first().is_some_and(u8::is_ascii_uppercase)
        && name
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}
