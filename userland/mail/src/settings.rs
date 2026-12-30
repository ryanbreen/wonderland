//! What the user set: variables, aliases, and the fields of a header that are shown or saved.
use bu_sys::accounts;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub const MAILBOXES: &str = "/var/mail";
/// What /etc/mail.rc is for a system that has none.
pub const COMMON: &str = "set append ask askcc crt dot save
ignore Received Message-Id Resent-Message-Id Status Mail-From Return-Path Via Delivered-To
";

/// Who runs the program.
pub struct Me {
    pub name: Vec<u8>,
    pub home: PathBuf,
}
impl Me {
    pub fn new() -> Option<Self> {
        let uid = bu_sys::user_ids().0;
        // Several accounts can have one number. The name counts only if it is one of them.
        let told = ["LOGNAME", "USER"].into_iter().filter_map(std::env::var_os);
        let known = told.filter_map(|name| accounts::user(name.as_encoded_bytes())).find(|user| user.uid == uid);
        let user = known.or_else(|| accounts::user_by_id(uid))?;
        let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
        let home = home.unwrap_or_else(|| bu_sys::os_string(user.home));
        Some(Self { name: user.name, home: home.into() })
    }
    /// Where the user's mail comes in.
    pub fn mailbox(&self) -> PathBuf {
        match std::env::var_os("MAIL").filter(|path| !path.is_empty()) {
            Some(path) => path.into(),
            None => mailbox_of(&self.name),
        }
    }
}
pub fn mailbox_of(user: &[u8]) -> PathBuf {
    Path::new(MAILBOXES).join(bu_sys::os_str(user))
}

/// Which fields of a header count: those of the first list, or all but those of the second.
#[derive(Default)]
pub struct Fields {
    pub retained: BTreeSet<Vec<u8>>,
    pub ignored: BTreeSet<Vec<u8>>,
}
impl Fields {
    pub fn keeps(&self, name: &[u8]) -> bool {
        let name = name.to_ascii_lowercase();
        match self.retained.is_empty() {
            true => !self.ignored.contains(&name),
            false => self.retained.contains(&name),
        }
    }
}

#[derive(Default)]
pub struct Settings {
    pub variables: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The last name that was added comes first.
    pub aliases: BTreeMap<Vec<u8>, Vec<Vec<u8>>>,
    pub alternates: Vec<Vec<u8>>,
    pub shown: Fields,
    pub saved: Fields,
}
impl Settings {
    pub fn has(&self, name: &str) -> bool {
        self.variables.contains_key(name.as_bytes())
    }
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.variables.get(name.as_bytes()).map(Vec::as_slice)
    }
    pub fn number(&self, name: &str) -> Option<usize> {
        std::str::from_utf8(self.get(name)?).ok()?.parse().ok()
    }
    /// A setting that a variable of the environment can have too.
    pub fn either(&self, name: &str) -> Option<Vec<u8>> {
        let own = self.get(name).map(<[u8]>::to_vec);
        let given = || std::env::var_os(name).map(std::ffi::OsString::into_encoded_bytes);
        own.or_else(given).filter(|value| !value.is_empty())
    }
    /// `NAME`, `NAME=VALUE`, or `noNAME`, which takes NAME away.
    pub fn set(&mut self, name: &[u8], value: &[u8]) {
        match name.strip_prefix(b"no") {
            Some(other) if !other.is_empty() => self.variables.remove(other),
            _ => self.variables.remove(&[b"no", name].concat()),
        };
        self.variables.insert(name.to_vec(), value.to_vec());
    }
    /// Put the members of an alias in the place of its name, and theirs again.
    pub fn expand(&self, name: &[u8]) -> Vec<Vec<u8>> {
        let (mut out, mut seen, mut left) = (Vec::new(), BTreeSet::new(), vec![name.to_vec()]);
        while let Some(name) = left.pop() {
            match self.aliases.get(&name) {
                Some(members) if seen.insert(name.clone()) => left.extend(members.iter().cloned()),
                // A member with the name of its alias is an address.
                _ => out.push(name),
            }
        }
        out
    }
    /// `~`, `~USER`, `$NAME`, and `${NAME}` in the name of a file.
    pub fn path(&self, me: &Me, word: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = word;
        if let Some(after) = word.strip_prefix(b"~") {
            let end = after.iter().position(|c| *c == b'/').unwrap_or(after.len());
            let home = match &after[..end] {
                b"" => Some(me.home.as_os_str().as_encoded_bytes().to_vec()),
                name => accounts::user(name).map(|user| user.home),
            };
            if let Some(home) = home {
                out = home;
                rest = &after[end..];
            }
        }
        while let Some(at) = rest.iter().position(|c| *c == b'$') {
            out.extend_from_slice(&rest[..at]);
            let after = &rest[at + 1..];
            let (name, next) = match after.strip_prefix(b"{") {
                Some(inner) => match inner.iter().position(|c| *c == b'}') {
                    Some(end) => (&inner[..end], &inner[end + 1..]),
                    None => (&b""[..], after),
                },
                None => {
                    let is_name = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_';
                    after.split_at(after.iter().position(|c| !is_name(c)).unwrap_or(after.len()))
                }
            };
            if name.is_empty() {
                out.push(b'$');
            } else {
                let value = std::env::var_os(OsStr::new(bu_sys::os_str(name)));
                out.extend(value.unwrap_or_default().into_encoded_bytes());
            }
            rest = next;
        }
        out.extend_from_slice(rest);
        out
    }
    /// The folder of the user's folders.
    pub fn folder(&self, me: &Me) -> Option<PathBuf> {
        let name = self.get("folder").filter(|name| !name.is_empty())?;
        Some(me.home.join(bu_sys::os_str(&self.path(me, name))))
    }
    pub fn mbox(&self, me: &Me) -> PathBuf {
        match self.either("MBOX") {
            Some(name) => self.file(me, &name),
            None => me.home.join("mbox"),
        }
    }
    /// The file that a word names, where `+NAME` is one in the folder of folders.
    pub fn file(&self, me: &Me, word: &[u8]) -> PathBuf {
        if let (Some(name), Some(folder)) = (word.strip_prefix(b"+"), self.folder(me)) {
            return folder.join(bu_sys::os_str(name));
        }
        bu_sys::os_string(self.path(me, word)).into()
    }
}

/// Cut a line into words. Quotes keep blanks, and a backslash keeps any character.
pub fn words(line: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let (mut all, mut one, mut quote) = (Vec::new(), None::<Vec<u8>>, None);
    let mut bytes = line.iter().copied();
    while let Some(c) = bytes.next() {
        match (c, quote) {
            (c, Some(open)) if c == open => quote = None,
            (b'\\', None | Some(b'"')) => one.get_or_insert_default().extend(bytes.next()),
            (c, Some(_)) => one.get_or_insert_default().push(c),
            (b'"' | b'\'', None) => {
                one.get_or_insert_default();
                quote = Some(c);
            }
            (c, None) if c.is_ascii_whitespace() => all.extend(one.take()),
            (c, None) => one.get_or_insert_default().push(c),
        }
    }
    if let Some(open) = quote {
        return Err(format!("Missing {}", char::from(open)));
    }
    all.extend(one);
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_keep_what_is_quoted() {
        let cut = words(b" set a=\"b c\"  'd \\' e\\ f '' ").unwrap();
        assert_eq!(cut, [&b"set"[..], b"a=b c", b"d \\", b"e f", b""]);
        assert!(words(b"a 'b").is_err());
    }

    #[test]
    fn aliases_that_go_in_circles_end() {
        let mut settings = Settings::default();
        for (name, members) in [("a", "b c"), ("b", "a d"), ("c", "c")] {
            let members = members.split(' ').map(|name| name.as_bytes().to_vec()).collect();
            settings.aliases.insert(name.into(), members);
        }
        let mut all = settings.expand(b"a");
        all.sort();
        assert_eq!(all, [b"a", b"c", b"d"]);
    }

    #[test]
    fn a_setting_and_its_opposite_exclude_each_other() {
        let mut settings = Settings::default();
        settings.set(b"dot", b"");
        settings.set(b"nodot", b"");
        assert!(!settings.has("dot") && settings.has("nodot"));
        settings.set(b"dot", b"");
        assert!(settings.has("dot") && !settings.has("nodot"));
    }
}
