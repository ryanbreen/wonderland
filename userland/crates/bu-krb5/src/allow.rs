//! Which user of this machine someone from a realm may be: the list ~/.k5login, and the rules
//! that krb5.conf has for names, both as MIT's documentation describes them.
use crate::{conf::Conf, Principal};
use bu_regex::{Options, Regex};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

impl Conf {
    /// Whether `who` may sign in as a user with this name, number, and home folder.
    pub fn lets(&self, who: &Principal, user: &str, uid: u32, home: &Path) -> bool {
        let file = match self.text("k5login_directory") {
            Some(folder) => Path::new(folder).join(user),
            None => home.join(".k5login"),
        };
        let list = match fs::OpenOptions::new()
            .read(true)
            // Opening a pipe would wait for its other end.
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
            .open(&file)
        {
            Ok(file) => listed(file, who, uid),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(_) => Some(false),
        };
        match list {
            Some(true) => true,
            Some(false) if self.on("k5login_authoritative", true) => false,
            _ => self.user(who).is_some_and(|name| name == user),
        }
    }
    /// The user with the name of someone from a realm. Only names of the usual realm say who
    /// someone is here, except by a rule.
    pub(crate) fn user(&self, who: &Principal) -> Option<String> {
        let names = who.names.iter().map(|name| legible(name));
        let names = names.collect::<Option<Vec<_>>>()?;
        let realm = legible(&who.realm)?;
        let own = self.home()? == realm;
        if own {
            // The names in the list are of this realm, and have none.
            let mut listed = self.named_users().into_iter();
            let own = |name: &str| Principal::parse(name.as_bytes()) == Some((who.names.clone(), None));
            if let Some((_, user)) = listed.find(|(name, _)| own(name)) {
                return Some(user.into());
            }
        }
        let plain = || match &names[..] {
            [name] if own => Some((*name).to_owned()),
            _ => None,
        };
        let rules = self.of_home("auth_to_local");
        if rules.is_empty() {
            return plain();
        }
        rules
            .iter()
            .find_map(|rule| match rule.strip_prefix("RULE:") {
                Some(rule) => by_rule(rule, &names, realm),
                None if *rule == "DEFAULT" => plain(),
                None => None,
            })
    }
}

/// Whether a list has a name. One that the user does not own, or that others can write,
/// lists no one.
fn listed(file: fs::File, who: &Principal, uid: u32) -> Option<bool> {
    const MOST: u64 = 1 << 20;
    let good = file.metadata().is_ok_and(|about| {
        let owned = about.uid() == uid || about.uid() == 0;
        about.is_file() && owned && about.mode() & 0o022 == 0
    });
    let mut text = Vec::new();
    let read = good && file.take(MOST).read_to_end(&mut text).is_ok();
    let same = |line: &[u8]| match Principal::parse(line) {
        Some((names, Some(realm))) => names == who.names && realm == who.realm,
        _ => false,
    };
    Some(read && text.split(|b| *b == b'\n').any(same))
}
/// A part of a name that can decide about a user of this machine: it is a text, and all of it shows.
/// U+FFFD stands in a file for what was no text.
fn legible(name: &[u8]) -> Option<&str> {
    let hidden = |c: char| c.is_control() || c == char::REPLACEMENT_CHARACTER;
    std::str::from_utf8(name).ok().filter(|name| !name.contains(hidden))
}

/// The name that a rule makes, such as `[2:$1;$2](.*;admin)s/;admin//`, if the rule is for a
/// name like this. A rule joins the parts of the name to one text. So none of them can have a mark
/// in it that would look there like the end of a part.
fn by_rule(rule: &str, parts: &[&str], realm: &str) -> Option<String> {
    if parts.iter().any(|part| part.contains(['/', '@'])) || realm.contains(['/', '@']) {
        return None;
    }
    let (mut name, mut rest) = match rule.strip_prefix('[') {
        None => (parts.join("/"), rule),
        Some(rule) => {
            let (count, rule) = rule.split_once(':')?;
            let (form, rest) = rule.split_once(']')?;
            if count.parse() != Ok(parts.len()) {
                return None;
            }
            let mut name = String::new();
            let mut letters = form.chars().peekable();
            while let Some(c) = letters.next() {
                if c != '$' {
                    name.push(c);
                    continue;
                }
                let mut number = String::new();
                while let Some(digit) = letters.next_if(char::is_ascii_digit) {
                    number.push(digit);
                }
                name += match number.parse::<usize>().ok()? {
                    0 => realm,
                    at => parts.get(at - 1)?,
                };
            }
            (name, rest)
        }
    };
    let regex = |text: &str| Regex::new(text, Options::default()).ok();
    if let Some(after) = rest.strip_prefix('(') {
        let (pattern, after) = after.split_once(')')?;
        if regex(pattern)?.find(&name).ok()?? != (0..name.len()) {
            return None;
        }
        rest = after;
    }
    // One change after the other, with space between them or none.
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Some(name).filter(|name| !name.is_empty());
        }
        let mut parts = rest.strip_prefix("s/")?.splitn(3, '/');
        let (from, to, after) = (regex(parts.next()?)?, parts.next()?, parts.next()?);
        let (all, after) = match after.strip_prefix('g') {
            Some(after) => (true, after),
            None => (false, after),
        };
        name = changed(&name, &from, to, all)?;
        rest = after;
    }
}
fn changed(name: &str, from: &Regex, to: &str, all: bool) -> Option<String> {
    let (mut out, mut at) = (String::new(), 0);
    while let Some(found) = from.find_at(name, at).ok()? {
        out += &name[at..found.start];
        out += to;
        at = found.end;
        if !all {
            break;
        }
        // After nothing at all, a letter has to pass.
        match name[at..].chars().next() {
            Some(c) if found.is_empty() => {
                out.push(c);
                at += c.len_utf8();
            }
            Some(_) => {}
            None => break,
        }
    }
    out += &name[at..];
    Some(out)
}
