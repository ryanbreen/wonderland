//! The sudoers(5) grammar.
use super::{
    alias::{Aliases, Kind, Place},
    defaults::{Entry as Settings, Operator, Scope, Setting},
    load::Directive,
    rules::{Alias, Args, Command, Host, Item, Runas, Spec, Tag, Tags, What, Who},
    Defaults, Error,
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    rc::Rc,
};

type Parsed<T> = Result<T, String>;
/// Reads the files of an include directive into the same policy.
type Include<'a> = &'a mut dyn FnMut(Directive, &mut Draft) -> Parsed<()>;

/// A policy whose files are still being read.
#[derive(Default)]
pub struct Draft {
    pub settings: Vec<Settings>,
    pub specs: Vec<Spec>,
    pub aliases: Aliases,
    pub errors: Vec<Error>,
    /// Whether a host list has an address.
    pub addressed: bool,
}

struct Parser<'a> {
    file: &'a Path,
    bytes: &'a [u8],
    at: usize,
    /// The alias names of this entry, and where they stand.
    uses: Vec<(Kind, String, usize)>,
    /// Whether a host list has an address.
    addressed: bool,
}

const ALIASES: [(&str, Kind); 5] = [
    ("User_Alias", Kind::User),
    ("Runas_Alias", Kind::Runas),
    ("Host_Alias", Kind::Host),
    ("Cmnd_Alias", Kind::Command),
    ("Cmd_Alias", Kind::Command),
];
/// Tags that ask for what this does not carry out. Their opposites say what is
/// so in any case, and are taken.
const LACKING: [Tag; 3] = [Tag::Intercept, Tag::LogInput, Tag::LogOutput];

/// The tag that a word names, and whether the word turns it on.
fn tag(word: &str) -> Option<(Tag, bool)> {
    let named = |&(tag, on, off, _)| match word {
        _ if word == on => Some((tag, true)),
        _ if word == off => Some((tag, false)),
        _ => None,
    };
    Tag::ALL.iter().find_map(named)
}

/// Read the entries of one file. After an error, go on behind the entry, so
/// that one look shows the other bad lines too. `include` gets each include directive
/// at its place among the rules.
pub fn parse(file: &Path, bytes: &[u8], draft: &mut Draft, include: Include<'_>) {
    let mut parser = Parser {
        file,
        bytes,
        at: 0,
        uses: Vec::new(),
        addressed: false,
    };
    while parser.at < bytes.len() {
        let start = parser.at;
        let parsed = parser.entry(draft).and_then(|entry| match entry {
            Entry::Nothing => Ok(()),
            Entry::Rule(users, lists) => {
                draft
                    .specs
                    .extend(lists.into_iter().map(|(hosts, commands)| Spec {
                        users: users.clone(),
                        hosts,
                        commands,
                        file: file.to_owned(),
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
        for (kind, name, at) in std::mem::take(&mut parser.uses) {
            let place = parser.place(at);
            draft.aliases.uses.push((kind, name, place));
        }
        if let Err(why) = parsed {
            draft.errors.push(Error {
                file: file.to_owned(),
                at: Some(parser.position(parser.at)),
                why,
            });
            parser.skip_entry();
        }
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
            None => Ok(()),
            Some(b'\n') => {
                self.at += 1;
                Ok(())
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
    fn skip_entry(&mut self) {
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b'\n' => return,
                b'\\' => self.at = (self.at + 1).min(self.bytes.len()),
                _ => {}
            }
        }
    }

    fn entry(&mut self, draft: &mut Draft) -> Parsed<Entry> {
        self.blank();
        match self.peek() {
            None | Some(b'\n') => return self.end().map(|()| Entry::Nothing),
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
            let settings = self.settings()?;
            self.end()?;
            draft.settings.push(Settings { scope, settings });
            return Ok(Entry::Nothing);
        }
        if let Some(&(_, kind)) = ALIASES.iter().find(|(word, _)| self.keyword(word)) {
            self.define(kind, &mut draft.aliases)?;
            return self.end().map(|()| Entry::Nothing);
        }
        let users = self.list(|p| p.who(Kind::User))?;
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
        Ok(Some(match mark {
            Some(b'@') => Scope::Host(self.list(Self::host)?),
            Some(b':') => Scope::User(self.list(|p| p.who(Kind::User))?),
            Some(b'>') => Scope::Runas(self.list(|p| p.who(Kind::Runas))?),
            _ => Scope::Command(self.list(|p| p.command(false))?),
        }))
    }

    /// `NAME = MEMBER, ...`, and more of them, each behind a `:`.
    fn define(&mut self, kind: Kind, aliases: &mut Aliases) -> Parsed<()> {
        loop {
            self.blank();
            let start = self.at;
            let name = self.word();
            if !alias(name.as_bytes()) || name == "ALL" {
                self.at = start;
                return Err(if name == "ALL" {
                    "syntax error, reserved word ALL used as an alias name".into()
                } else {
                    "syntax error: the name of an alias was expected".into()
                });
            }
            self.blank();
            if !self.next_is(b'=') {
                return Err("syntax error: '=' was expected".into());
            }
            let place = self.place(start);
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
                    let members = self.list(|p| p.command(true))?;
                    aliases.commands.define(name, members, place)
                }
            }
            .inspect_err(|_| self.at = start)?;
            if !self.next_is(b':') {
                return Ok(());
            }
        }
    }

    fn include_path(&mut self) -> Parsed<Vec<u8>> {
        self.blank();
        let path = if self.next_is(b'"') {
            self.quoted()?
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
    /// The same in a name, where `\xHH` is the byte with that number.
    fn escaped_in_name(&mut self) -> Parsed<u8> {
        let hex = |byte: u8| char::from(byte).to_digit(16).map(|digit| digit as u8);
        if let Some(&[b'x', high, low]) = self.bytes.get(self.at + 1..self.at + 4) {
            if let (Some(high), Some(low)) = (hex(high), hex(low)) {
                self.at += 4;
                return Ok(high << 4 | low);
            }
        }
        self.escaped()
    }
    /// The rest of a quoted string.
    fn quoted(&mut self) -> Parsed<Vec<u8>> {
        self.quoted_with(Self::escaped)
    }
    fn quoted_with(&mut self, escaped: fn(&mut Self) -> Parsed<u8>) -> Parsed<Vec<u8>> {
        let mut text = Vec::new();
        loop {
            match self.peek() {
                None | Some(b'\n') => return Err("syntax error: unclosed quote".into()),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(text);
                }
                Some(b'\\') => text.push(escaped(self)?),
                Some(byte) => {
                    text.push(byte);
                    self.at += 1;
                }
            }
        }
    }

    fn settings(&mut self) -> Parsed<Vec<Setting>> {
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
            while let Some(byte) = self
                .peek()
                .filter(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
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
            if let Some(operator) = operator {
                self.at += usize::from(operator != Operator::Set);
                if !self.next_is(b'=') {
                    return Err("syntax error: '=' was expected".into());
                }
                self.blank();
                value = Some((operator, self.value()?));
            }
            let end = self.at;
            let setting = Setting { name, on, value };
            if let Err(why) = Defaults::default().apply(&setting) {
                self.at = start;
                return Err(why);
            }
            settings.push(setting);
            self.at = end;
            self.blank();
            if !self.next_is(b',') {
                return Ok(settings);
            }
        }
    }
    fn value(&mut self) -> Parsed<Vec<u8>> {
        if self.next_is(b'"') {
            return self.quoted();
        }
        let mut value = Vec::new();
        while let Some(byte) = self.peek() {
            match byte {
                b' ' | b'\t' | b'\n' | b',' | b'#' => break,
                b'\\' => value.push(self.escaped()?),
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
        let mut items = Vec::new();
        loop {
            let negated = self.negation();
            let value = member(self)?;
            items.push(Item { negated, value });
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
                b'\\' => name.push(self.escaped_in_name()?),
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
            self.quoted_with(Self::escaped_in_name).and_then(|text| {
                // Quotes hold the prefix too.
                let mut inner = Parser {
                    file: self.file,
                    bytes: &text,
                    at: 0,
                    uses: Vec::new(),
                    addressed: false,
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
        if who.is_err() {
            self.at = start;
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
            Some(b'+') => return Err("netgroups are not supported".into()),
            Some(b':') if group => return Err("groups of other databases are not supported".into()),
            Some(b'%') if plain => return Err("syntax error: a runas group has no '%'".into()),
            _ => {}
        }
        let name = rest(self)?;
        if group {
            return Ok(Who::Group(name));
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
        if self.peek() == Some(b'+') {
            return Err("netgroups are not supported".into());
        }
        if let Some(address) = self.address()? {
            self.addressed = true;
            return Ok(address);
        }
        let quoted = self.next_is(b'"');
        let name = if quoted { self.quoted()? } else { self.name()? };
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
        let mut tags = Tags::default();
        loop {
            self.blank();
            if self.next_is(b'(') {
                runas = Some(Rc::new(self.runas()?));
            }
            loop {
                self.blank();
                let start = self.at;
                let word = self.word();
                self.blank();
                let named = tag(&word);
                match self.peek() {
                    // An alias can stand before a colon too.
                    Some(b':') if named.is_some() || word.starts_with("sha") => match named {
                        Some((tag, on)) if !(on && LACKING.contains(&tag)) => {
                            tags.set(tag, on);
                            self.at += 1;
                        }
                        _ => {
                            self.at = start;
                            return Err(format!("the tag or digest {word} is not supported"));
                        }
                    },
                    Some(b'=') if !word.is_empty() => {
                        self.at = start;
                        return Err(format!("the option {word} is not supported"));
                    }
                    _ => {
                        self.at = start;
                        break;
                    }
                }
            }
            let negated = self.negation();
            let what = self.command(true)?;
            commands.push(Command {
                runas: runas.clone(),
                tags,
                negated,
                what,
            });
            self.blank();
            if !self.next_is(b',') {
                return Ok(commands);
            }
        }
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
            if self.peek() != Some(b')') {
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
        if self.peek() != Some(b'/') {
            let word = self.word();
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
            self.at = start;
            return match &word[..] {
                "list" => Err("the command list is not supported".into()),
                _ if self.peek() == Some(b'^') => {
                    Err("regular expressions are not supported".into())
                }
                _ => Err("syntax error: an absolute path or ALL was expected".into()),
            };
        }
        let path = self.pattern()?;
        // As in the original, the path of sudoedit is its name.
        if path.ends_with(b"/sudoedit") {
            return self.edit(arguments);
        }
        if !arguments {
            return Ok(What::Path(path, Args::Any));
        }
        let args = self.arguments()?;
        if path.ends_with(b"/") && args.is_some() {
            return Err("a directory takes no arguments".into());
        }
        Ok(What::Path(
            path,
            match args {
                None => Args::Any,
                Some(args) if args.is_empty() => Args::None,
                Some(args) => Args::Like(args.join(&b' ')),
            },
        ))
    }
    /// The files behind `sudoedit`.
    fn edit(&mut self, arguments: bool) -> Parsed<What> {
        let files = if arguments { self.arguments()? } else { None };
        Ok(What::Edit(files))
    }
    /// The patterns behind a command. `""` alone stands for no argument.
    fn arguments(&mut self) -> Parsed<Option<Vec<Vec<u8>>>> {
        let mut args: Option<Vec<Vec<u8>>> = None;
        // Escaped quotes are an argument.
        let mut quotes = false;
        loop {
            self.blank();
            if matches!(self.peek(), None | Some(b'\n' | b'#' | b',' | b':')) {
                break;
            }
            if args.is_none() && self.peek() == Some(b'^') {
                return Err("regular expressions are not supported".into());
            }
            let start = self.at;
            let word = self.pattern()?;
            quotes = args.is_none() && self.bytes[start..self.at] == *b"\"\"";
            args.get_or_insert_with(Vec::new).push(word);
        }
        Ok(if quotes { Some(Vec::new()) } else { args })
    }
    /// One word of a command. Only the escapes that this grammar needs end
    /// here. The matcher gets the others.
    fn pattern(&mut self) -> Parsed<Vec<u8>> {
        let start = self.at;
        let mut word = Vec::new();
        while let Some(byte) = self.peek() {
            match byte {
                b' ' | b'\t' | b'\n' | b',' | b':' | b'#' => break,
                b'=' => return Err("syntax error: '=' in a command needs a backslash".into()),
                b'\\' => {
                    let byte = self.escaped()?;
                    if !b",:=#\\ \t\"".contains(&byte) {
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

/// Whether a name has the form of an alias.
fn alias(name: &[u8]) -> bool {
    name.first().is_some_and(u8::is_ascii_uppercase)
        && name
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}
