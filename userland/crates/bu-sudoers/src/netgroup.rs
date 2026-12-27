//! /etc/netgroup: groups of users and of hosts, each a list of triples
//! `(HOST,USER,DOMAIN)` and of other groups.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    os::unix::ffi::OsStrExt,
    path::Path,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Member {
    /// An empty field matches anything.
    Triple([Vec<u8>; 3]),
    Group(Vec<u8>),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Netgroups {
    groups: BTreeMap<Vec<u8>, Vec<Member>>,
    /// The NIS domain of this host. Without one, no domain is compared.
    domain: Option<Vec<u8>>,
}

/// The members in the rest of a line. A triple without its end is the last one,
/// and it does not count.
fn members(mut text: &[u8]) -> Vec<Member> {
    let mut found = Vec::new();
    loop {
        text = text.trim_ascii_start();
        if let Some(rest) = text.strip_prefix(b"(") {
            let Some(end) = rest.iter().position(|&b| b == b')') else {
                return found;
            };
            let mut fields = rest[..end].splitn(3, |&b| b == b',');
            let mut field = || fields.next().map(|own| own.trim_ascii().to_vec());
            let (Some(host), Some(user), Some(domain)) = (field(), field(), field()) else {
                return found;
            };
            found.push(Member::Triple([host, user, domain]));
            text = &rest[end + 1..];
            continue;
        }
        if text.is_empty() {
            return found;
        }
        let end = text.iter().position(u8::is_ascii_whitespace);
        let (name, rest) = text.split_at(end.unwrap_or(text.len()));
        found.push(Member::Group(name.to_vec()));
        text = rest;
    }
}

/// The services that nsswitch.conf(5) has for a database, or the usual ones if it has no
/// line for that.
pub fn services(config: &[u8], database: &[u8], usual: &[&str]) -> Vec<String> {
    let line = config.split(|&b| b == b'\n').find_map(|line| {
        let line = line.split(|&b| b == b'#').next()?.trim_ascii_start();
        let rest = line.strip_prefix(database)?.trim_ascii_start();
        rest.strip_prefix(b":")
    });
    let Some(line) = line else {
        return usual.iter().map(|name| name.to_string()).collect();
    };
    // What stands in brackets says when to go on to the next one.
    let mut inside = false;
    let line: Vec<u8> = line
        .iter()
        .map(|&b| {
            inside = b == b'[' || inside && b != b']';
            if inside || b == b']' { b' ' } else { b }
        })
        .collect();
    let line = String::from_utf8_lossy(&line);
    line.split_ascii_whitespace().map(str::to_string).collect()
}

/// A file that need not be there.
fn read(path: &Path) -> Result<Vec<u8>, String> {
    match fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        found => found.map_err(|e| format!("{}: {}", path.display(), bu_sys::errno::reason(&e))),
    }
}

impl Netgroups {
    /// Read the file, if it is what this host uses. The error says why who is in
    /// a netgroup cannot be known.
    pub fn read(root: &Path) -> Result<Self, String> {
        let domain = bu_sys::system_fields().ok().map(|own| own[5].as_bytes().to_vec());
        let domain = domain.filter(|name| !name.is_empty() && name != b"(none)");
        let mut files = false;
        for service in services(&read(&root.join("etc/nsswitch.conf"))?, b"netgroup", &["files"]) {
            match &service[..] {
                "files" => files = true,
                // Without a domain it has nothing.
                "nis" if domain.is_none() => {}
                _ => return Err(format!("netgroups of the service \"{service}\" are not supported")),
            }
        }
        let text = if files { read(&root.join("etc/netgroup"))? } else { Vec::new() };
        Ok(Self::parse(&text, domain))
    }
    fn parse(text: &[u8], domain: Option<Vec<u8>>) -> Self {
        let mut joined = Vec::new();
        for line in text.split(|&b| b == b'\n') {
            match line.strip_suffix(b"\\") {
                Some(start) => joined.extend([start, b" "].concat()),
                None => joined.extend([line, b"\n"].concat()),
            }
        }
        let mut groups = BTreeMap::new();
        for line in joined.split(|&b| b == b'\n') {
            let end = line.iter().position(u8::is_ascii_whitespace);
            let (name, rest) = line.split_at(end.unwrap_or(line.len()));
            // The first line of a name counts.
            if !name.is_empty() && !groups.contains_key(name) {
                groups.insert(name.to_vec(), members(rest));
            }
        }
        Self { groups, domain }
    }

    pub fn knows(&self, name: &[u8]) -> bool {
        self.groups.contains_key(name)
    }
    /// The hosts and the users of a netgroup, with those of the groups in it, as
    /// far as they are for this domain.
    fn pairs(&self, name: &[u8]) -> Vec<(&[u8], &[u8])> {
        let mut found = Vec::new();
        let mut seen = BTreeSet::new();
        let mut left = vec![name];
        while let Some(name) = left.pop() {
            if !seen.insert(name) {
                continue;
            }
            for member in self.groups.get(name).into_iter().flatten() {
                match member {
                    Member::Group(name) => left.push(name),
                    Member::Triple([host, user, domain]) => {
                        let mut own = self.domain.iter();
                        if domain.is_empty() || own.all(|own| own == domain) {
                            found.push((&host[..], &user[..]));
                        }
                    }
                }
            }
        }
        found
    }
    /// Whether a netgroup has a triple for this host and this user. A field that is
    /// not known, or does not count, matches.
    pub fn has(&self, name: &[u8], host: impl Fn(&[u8]) -> bool, own: Option<&[u8]>) -> bool {
        let user = |user: &[u8]| user.is_empty() || own.is_none_or(|own| own == user);
        let mut pairs = self.pairs(name).into_iter();
        pairs.any(|(h, u)| user(u) && (h.is_empty() || host(h)))
    }
    pub fn hosts(&self, name: &[u8]) -> Vec<&[u8]> {
        self.pairs(name).into_iter().map(|(host, _)| host).collect()
    }
}

/// The answers are those of Debian's sudo for the same file.
#[test]
fn members_of_netgroups() {
    let text = b"# a comment (,ann,)\nadmins (,ann,) (-,bob,)\nall (,,)\nnone (-,-,-)\n\
        nested admins (,root,)\nloop1 loop2 (,ann,)\nloop2 loop1 (,bob,)\nhosts (box,,)\n\
        upper (BOX,ANN,)\ndom (,ann,other.dom)\nother (far,ann,)\ncont (x,bob,) \\\n  (,ann,)\n\
        sp ( , ann , )\nhalf (,ann\ntail (,ann,) # (,bob,)\ndup (,bob,)\ndup (,ann,)\n\
        tab\t(,ann,)\nbare ann\n lead (,ann,)\ncommas (,ann,),(,bob,)\nempty\ndash (,-,)\n";
    let groups = Netgroups::parse(text, None);
    for (name, ann, bob, host) in [
        ("admins", true, true, true),
        ("all", true, true, true),
        ("none", false, false, false),
        ("nested", true, true, true),
        ("loop1", true, true, true),
        ("loop2", true, true, true),
        ("hosts", true, true, true),
        ("upper", false, false, true),
        ("dom", true, false, true),
        ("other", true, false, false),
        ("cont", true, true, true),
        ("sp", true, false, true),
        ("half", false, false, false),
        ("tail", true, true, true),
        ("dup", false, true, true),
        ("tab", true, false, true),
        ("bare", false, false, false),
        ("lead", false, false, false),
        ("commas", true, false, true),
        ("empty", false, false, false),
        ("dash", false, false, true),
        ("missing", false, false, false),
    ] {
        let name = name.as_bytes();
        let has = |own: &[u8]| groups.has(name, |_| true, Some(own));
        let got = [has(b"ann"), has(b"bob")];
        assert_eq!(got, [ann, bob], "{}", String::from_utf8_lossy(name));
        let own = groups.has(name, |own| own.eq_ignore_ascii_case(b"box"), None);
        assert_eq!(own, host, "{}", String::from_utf8_lossy(name));
    }
    for (domain, ann) in [("other.dom", true), ("my.dom", false)] {
        let groups = Netgroups::parse(text, Some(domain.into()));
        let has = |name: &[u8]| groups.has(name, |_| true, Some(b"ann"));
        assert_eq!((has(b"dom"), has(b"admins")), (ann, true));
    }
}

#[test]
fn services_of_nsswitch() {
    for (text, wanted) in [
        ("passwd: files\n", &["files"][..]),
        ("netgroup: nis\n", &["nis"]),
        ("netgroup:\tnis [NOTFOUND=return !X=y] files # sss\n", &["nis", "files"]),
        ("#netgroup: nis\n netgroup : files sss\n", &["files", "sss"]),
        ("netgroup:\n", &[]),
    ] {
        assert_eq!(services(text.as_bytes(), b"netgroup", &["files"]), wanted, "{text}");
    }
}
