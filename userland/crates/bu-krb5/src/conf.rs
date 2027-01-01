//! The configuration of Kerberos, krb5.conf, as MIT's documentation describes it.
use crate::{crypt::Kind, Error};
use bu_sys::rights::own_file;
use std::{ffi::OsString, fs, path::Path};

#[derive(Clone, Debug)]
enum Value {
    Text(String),
    Section(Section),
}
#[derive(Clone, Debug, Default)]
struct Section {
    entries: Vec<(String, Value)>,
    /// No later file adds to it.
    last: bool,
}
impl Section {
    /// The section of a name, which is made if it is not there.
    fn under(&mut self, name: &str) -> &mut Self {
        let find =
            |(own, value): &(String, Value)| own == name && matches!(value, Value::Section(_));
        let at = self.entries.iter().position(find).unwrap_or_else(|| {
            let new = Value::Section(Self::default());
            self.entries.push((name.into(), new));
            self.entries.len() - 1
        });
        match &mut self.entries[at].1 {
            Value::Section(section) => section,
            Value::Text(_) => unreachable!("the position is that of a section"),
        }
    }
    /// Add what a later file has.
    fn join(&mut self, other: Self) {
        if self.last {
            return;
        }
        for (name, value) in other.entries {
            match value {
                Value::Section(section) => self.under(&name).join(section),
                text => self.entries.push((name, text)),
            }
        }
        self.last = other.last;
    }
    fn sections<'a, 'b>(&'a self, name: &'b str) -> impl Iterator<Item = &'a Self> + use<'a, 'b> {
        self.entries
            .iter()
            .filter_map(move |(own, value)| match value {
                Value::Section(section) if own == name => Some(section),
                _ => None,
            })
    }
    fn texts<'a, 'b>(&'a self, name: &'b str) -> impl Iterator<Item = &'a str> + use<'a, 'b> {
        self.entries
            .iter()
            .filter_map(move |(own, value)| match value {
                Value::Text(text) if own == name => Some(&text[..]),
                _ => None,
            })
    }
}

/// How the name of a server becomes the one that the realm knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Canon {
    /// As DNS has it.
    Always,
    Never,
    /// As it is, and then as DNS has it if the realm knows no such server.
    Fallback,
}

#[derive(Clone, Debug, Default)]
pub struct Conf(Section);
impl Conf {
    /// The files that the environment names, or the usual one.
    pub fn load() -> Result<Self, Error> {
        let names = own_file("KRB5_CONFIG").unwrap_or_else(|| "/etc/krb5.conf".into());
        let mut all = Section::default();
        for path in std::env::split_paths(&names) {
            // A folder counts as `includedir`.
            let mut own = Section::default();
            if path.is_dir() {
                folder(&path, &mut own, 0)?;
            } else {
                match fs::read(&path) {
                    Ok(text) => parse(&text, &path, &mut own, 0)?,
                    Err(_) => continue,
                }
            }
            all.join(own);
        }
        Ok(Self(all))
    }
    /// One text alone.
    pub fn read(text: &str) -> Result<Self, Error> {
        let mut all = Section::default();
        parse(text.as_bytes(), Path::new("krb5.conf"), &mut all, 0)?;
        Ok(Self(all))
    }
    fn setting(&self, name: &str) -> Option<&str> {
        let mut sections = self.0.sections("libdefaults");
        sections.find_map(|section| section.texts(name).next())
    }
    pub(crate) fn on(&self, name: &str, usual: bool) -> bool {
        self.setting(name)
            .map_or(usual, |text| truth(text).unwrap_or(usual))
    }
    pub(crate) fn text(&self, name: &str) -> Option<&str> {
        self.setting(name)
    }
    /// A length of time, in seconds: a number of them, or a number of minutes, hours, or days with
    /// the letter for it.
    pub(crate) fn span(&self, name: &str, usual: i64) -> i64 {
        let read = |text: &str| {
            let at = text
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(text.len());
            let unit = match text[at..].trim() {
                "" | "s" => 1,
                "m" => 60,
                "h" => 3600,
                "d" => 86400,
                _ => return None,
            };
            text[..at].parse::<i64>().ok()?.checked_mul(unit)
        };
        self.setting(name).and_then(read).unwrap_or(usual)
    }
    /// The realm of a name that has none.
    pub fn home(&self) -> Option<&str> {
        self.setting("default_realm")
    }
    /// The name of the file with the keys of this machine's services.
    pub(crate) fn keytab(&self) -> Result<String, Error> {
        let named = own_file("KRB5_KTNAME").and_then(|name| name.into_string().ok());
        if let Some(name) = named.filter(|name| !name.is_empty()) {
            return Ok(name);
        }
        let name = self.setting("default_keytab_name");
        expand(name.unwrap_or("/etc/krb5.keytab"))
    }
    /// The settings of a name in the section of the usual realm.
    pub(crate) fn of_home(&self, name: &str) -> Vec<&str> {
        let home = self.home().unwrap_or_default();
        let realms = self.0.sections("realms");
        let own = realms.flat_map(|realms| realms.sections(home));
        own.flat_map(|realm| realm.texts(name)).collect()
    }
    /// The users that the usual realm names for some of its own names.
    pub(crate) fn named_users(&self) -> Vec<(&str, &str)> {
        let home = self.home().unwrap_or_default();
        let realms = self.0.sections("realms");
        let own = realms.flat_map(|realms| realms.sections(home));
        let lists = own.flat_map(|realm| realm.sections("auth_to_local_names"));
        let entries = lists.flat_map(|list| &list.entries);
        let texts = entries.filter_map(|(name, value)| match value {
            Value::Text(user) => Some((&name[..], &user[..])),
            Value::Section(_) => None,
        });
        texts.collect()
    }
    /// The name of the cache that the user means.
    pub(crate) fn cache(&self) -> Result<Vec<u8>, Error> {
        use std::os::unix::ffi::OsStringExt;
        if let Some(name) = own_file("KRB5CCNAME").filter(|name| !name.is_empty()) {
            return Ok(OsString::into_vec(name));
        }
        let name = self.setting("default_ccache_name");
        expand(name.unwrap_or("FILE:/tmp/krb5cc_%{uid}")).map(String::into_bytes)
    }
    pub(crate) fn canon(&self) -> Canon {
        match self.setting("dns_canonicalize_hostname") {
            Some(text) if text.eq_ignore_ascii_case("fallback") => Canon::Fallback,
            Some(text) if truth(text) == Some(false) => Canon::Never,
            _ => Canon::Always,
        }
    }
    /// The servers of a realm that the file names.
    pub(crate) fn servers(&self, realm: &str) -> Vec<&str> {
        let realms = self.0.sections("realms");
        let own = realms.flat_map(|realms| realms.sections(realm));
        own.flat_map(|realm| realm.texts("kdc")).collect()
    }
    /// The realm of a server, if the file tells: that of its own name, then of the
    /// domains that it is in.
    pub(crate) fn realm_of(&self, host: &str) -> Option<&str> {
        let find = |name: &str| {
            let mut sections = self.0.sections("domain_realm");
            sections.find_map(|section| section.texts(name).next())
        };
        let mut found = find(host);
        let mut rest = host;
        while let Some(at) = rest.find('.').filter(|_| found.is_none()) {
            found = find(&rest[at..]).or_else(|| find(&rest[at + 1..]));
            rest = &rest[at + 1..];
        }
        found
    }
    /// The kinds of encryption to ask for, the best one first.
    pub(crate) fn kinds(&self) -> Vec<Kind> {
        let lists = ["default_tgs_enctypes", "permitted_enctypes"];
        let list = lists.iter().find_map(|name| self.setting(name));
        let Some(list) = list else {
            return Kind::ALL.to_vec();
        };
        let mut kinds: Vec<Kind> = Vec::new();
        for word in list.split(|c: char| c == ',' || c.is_whitespace()) {
            let (word, less) = match word.strip_prefix('-') {
                Some(word) => (word, true),
                None => (word.strip_prefix('+').unwrap_or(word), false),
            };
            let named: &[Kind] = match &word.to_ascii_lowercase()[..] {
                "default" => &Kind::ALL,
                "aes" => &Kind::ALL,
                "aes256-cts-hmac-sha1-96" | "aes256-cts" | "aes256-sha1" => &[Kind::Aes256Sha1],
                "aes128-cts-hmac-sha1-96" | "aes128-cts" | "aes128-sha1" => &[Kind::Aes128Sha1],
                "aes256-cts-hmac-sha384-192" | "aes256-sha2" => &[Kind::Aes256Sha2],
                "aes128-cts-hmac-sha256-128" | "aes128-sha2" => &[Kind::Aes128Sha2],
                _ => &[],
            };
            kinds.retain(|kind| !less || !named.contains(kind));
            if !less {
                let new: Vec<_> = named.iter().filter(|kind| !kinds.contains(kind)).collect();
                kinds.extend(new);
            }
        }
        kinds
    }
}

fn truth(text: &str) -> Option<bool> {
    match &text.to_ascii_lowercase()[..] {
        "y" | "yes" | "true" | "t" | "1" | "on" => Some(true),
        "n" | "no" | "false" | "f" | "0" | "off" | "nil" => Some(false),
        _ => None,
    }
}
/// Put in what `%{uid}` and others stand for.
fn expand(text: &str) -> Result<String, Error> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("%{") {
        let (before, tail) = rest.split_at(at);
        let bad = || Error::Failed(format!("krb5.conf: cannot expand {tail}"));
        let (name, after) = tail[2..].split_once('}').ok_or_else(bad)?;
        let (own, effective) = bu_sys::user_ids();
        out += before;
        match name {
            "uid" | "USERID" => out += &own.to_string(),
            "euid" => out += &effective.to_string(),
            "TEMP" => {
                let temp = std::env::var("TMPDIR").ok().filter(|dir| !dir.is_empty());
                out += &temp.unwrap_or_else(|| "/tmp".into());
            }
            "null" => {}
            _ => return Err(bad()),
        }
        rest = after;
    }
    Ok(out + rest)
}

/// The files of a folder that count: names of letters, digits, dashes, and underscores,
/// and those that end in `.conf`.
fn folder(path: &Path, all: &mut Section, deep: u32) -> Result<(), Error> {
    let bad = |_| Error::Failed(format!("cannot read {}", path.display()));
    let mut names = Vec::new();
    for entry in fs::read_dir(path).map_err(bad)? {
        names.extend(entry.map_err(bad)?.file_name().into_string().ok());
    }
    names.retain(|name| {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        name.chars().all(plain) || name.ends_with(".conf") && !name.starts_with('.')
    });
    names.sort();
    names
        .iter()
        .try_for_each(|name| include(&path.join(name), all, deep))
}
fn include(path: &Path, all: &mut Section, deep: u32) -> Result<(), Error> {
    let text = fs::read(path);
    let text = text.map_err(|_| Error::Failed(format!("cannot read {}", path.display())))?;
    parse(&text, path, all, deep)
}
/// Add what a file says to a section. An error names the line.
fn parse(text: &[u8], path: &Path, all: &mut Section, deep: u32) -> Result<(), Error> {
    const DEEPEST: u32 = 10;
    let text = String::from_utf8_lossy(text);
    // Where the current line belongs: the names of the sections that are open.
    let mut open: Vec<String> = Vec::new();
    let mut lines = text.lines().enumerate().peekable();
    while let Some((at, line)) = lines.next() {
        let bad = || Error::Failed(format!("{}: bad line {}", path.display(), at + 1));
        let word = line.split_once(char::is_whitespace);
        if let Some((word @ ("include" | "includedir"), name)) = word {
            let name = Path::new(name.trim());
            if deep >= DEEPEST {
                return Err(bad());
            }
            match word {
                "include" => include(name, all, deep + 1)?,
                _ => folder(name, all, deep + 1)?,
            }
            continue;
        }
        let line = line.trim();
        if line.starts_with("module ") {
            let path = path.display();
            return Err(Error::Refused(format!("{path}: modules are not supported")));
        }
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let (name, rest) = rest.split_once(']').ok_or_else(bad)?;
            if open.len() > 1 || !matches!(rest.trim(), "" | "*") {
                return Err(bad());
            }
            open = vec![name.trim().to_owned()];
            let section = all.under(&open[0]);
            section.last |= rest.trim() == "*";
            continue;
        }
        if let Some(rest) = line.strip_prefix('}') {
            if open.len() < 2 || !matches!(rest.trim(), "" | "*") {
                return Err(bad());
            }
            let section = open
                .iter()
                .fold(&mut *all, |section, name| section.under(name));
            section.last |= rest.trim() == "*";
            open.pop();
            continue;
        }
        if open.is_empty() {
            // Nothing before the first section counts.
            continue;
        }
        let (name, value) = line.split_once('=').ok_or_else(bad)?;
        let (name, value) = (name.trim(), value.trim());
        let (name, last) = match name.strip_suffix('*') {
            Some(name) => (name.trim_end(), true),
            None => (name, false),
        };
        if name.is_empty() {
            return Err(bad());
        }
        let section = open
            .iter()
            .fold(&mut *all, |section, name| section.under(name));
        // The brace of a section can stand on the next line. An empty value is `""`.
        let below = value.is_empty() && lines.peek().is_some();
        if below && lines.next().is_none_or(|(_, line)| line.trim() != "{") {
            return Err(bad());
        }
        match value {
            _ if below || value == "{" => {
                section.under(name).last |= last;
                open.push(name.to_owned());
            }
            _ => {
                let value = Value::Text(quoted(value));
                section.entries.push((name.to_owned(), value));
            }
        }
    }
    Ok(())
}
/// A value, which can be in quotation marks.
fn quoted(text: &str) -> String {
    let Some(inside) = text.strip_prefix('"') else {
        return text.to_owned();
    };
    let mut out = String::new();
    let mut letters = inside.chars();
    while let Some(c) = letters.next() {
        match c {
            '"' => break,
            '\\' => match letters.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('b') => out.push('\u{8}'),
                Some(c) => out.push(c),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

#[test]
fn files() {
    let text = "\
# a comment
[libdefaults]
 default_realm = A.EXAMPLE
 dns_canonicalize_hostname = fallback
 rdns = no
 permitted_enctypes = DEFAULT -aes256-cts, rc4
 default_ccache_name = \"FILE:/x y/%{null}cc\"
[realms]
 A.EXAMPLE = {
  kdc = one.example
  ; another
  kdc = two.example:88
 }
 B.EXAMPLE =
 {
  kdc = three.example
 }
[domain_realm]
 .a.example = A.EXAMPLE
 b.example = B.EXAMPLE
 own.a.example = B.EXAMPLE
[realms]
 A.EXAMPLE = {
  kdc = four.example
 }
";
    let conf = Conf::read(text).unwrap();
    let servers = ["one.example", "two.example:88", "four.example"];
    assert_eq!(conf.servers("A.EXAMPLE"), servers);
    assert_eq!(conf.servers("B.EXAMPLE"), ["three.example"]);
    assert_eq!(conf.canon(), Canon::Fallback);
    assert!(!conf.on("rdns", true) && conf.on("dns_lookup_kdc", true));
    let kinds = [Kind::Aes128Sha1, Kind::Aes256Sha2, Kind::Aes128Sha2];
    assert_eq!(conf.kinds(), kinds);
    assert_eq!(
        expand(conf.text("default_ccache_name").unwrap()).unwrap(),
        "FILE:/x y/cc"
    );
    for (host, realm) in [
        ("own.a.example", Some("B.EXAMPLE")),
        ("x.a.example", Some("A.EXAMPLE")),
        ("y.x.a.example", Some("A.EXAMPLE")),
        ("a.example", None),
        ("b.example", Some("B.EXAMPLE")),
        ("x.b.example", Some("B.EXAMPLE")),
        ("c.example", None),
    ] {
        assert_eq!(conf.realm_of(host), realm, "{host}");
    }
    let empty = Conf::read("; a\nb\n[libdefaults]\nqualify_shortname = \"\"\n[realms]").unwrap();
    assert_eq!(empty.text("qualify_shortname"), Some(""));
    let bads = [
        "[a",
        "[a]\nx",
        "[a]\nx =\n\ny = 1",
        "[a]\n}",
        "[a]\nx = {\n[b]\n}",
    ];
    for bad in bads {
        assert!(Conf::read(bad).is_err(), "{bad}");
    }
    // What an earlier file closes, a later one leaves alone.
    let mut one = Conf::read("[a]*\nx = 1\n[b]\nx = {\n y = 1\n}*\nz = {\n y = 1\n}").unwrap();
    one.0.join(
        Conf::read("[a]\nx = 2\n[b]\nx = {\n y = 2\n}\nz = {\n y = 2\n}")
            .unwrap()
            .0,
    );
    let count = |section: &str, name: &str| {
        let mut own = one.0.sections(section).flat_map(|s| s.sections(name));
        own.next().map(|s| s.texts("y").count())
    };
    assert_eq!(one.0.sections("a").next().unwrap().texts("x").count(), 1);
    assert_eq!((count("b", "x"), count("b", "z")), (Some(1), Some(2)));
}
