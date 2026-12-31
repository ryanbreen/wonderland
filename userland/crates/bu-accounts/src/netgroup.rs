//! netgroup(5) from /etc/netgroup: groups of users and of hosts, each a list of triples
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
    /// A triple that is not whole. It and the rest of the line do not count.
    Broken,
}

#[derive(Debug, Clone, Default)]
pub struct Netgroups {
    groups: BTreeMap<Vec<u8>, Vec<Member>>,
    /// The NIS domain of this host. Without one, no domain is compared.
    domain: Option<Vec<u8>>,
    /// Whether the file has a byte that is zero, which no text has.
    is_damaged: bool,
}

/// The members in the rest of a line, up to a triple that is not whole.
fn members(mut text: &[u8]) -> Vec<Member> {
    let mut found = Vec::new();
    loop {
        text = text.trim_ascii_start();
        if let Some(rest) = text.strip_prefix(b"(") {
            let Some(end) = rest.iter().position(|&b| b == b')') else {
                found.push(Member::Broken);
                return found;
            };
            let mut fields = rest[..end].splitn(3, |&b| b == b',');
            let mut field = || fields.next().map(|own| own.trim_ascii().to_vec());
            let (Some(host), Some(user), Some(domain)) = (field(), field(), field()) else {
                found.push(Member::Broken);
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
        for service in bu_sys::accounts::services(&read(&root.join("etc/nsswitch.conf"))?, b"netgroup", &["files"]) {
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
        Self { groups, domain, is_damaged: text.contains(&0) }
    }

    pub fn knows(&self, name: &[u8]) -> bool {
        self.groups.contains_key(name)
    }
    /// Whether the file is damaged where it says who is in a netgroup, so that somebody can be missing.
    pub fn is_damaged(&self, name: &[u8]) -> bool {
        self.is_damaged || self.members(name).any(|member| *member == Member::Broken)
    }
    /// The members of a netgroup and of those in it.
    fn members<'a>(&'a self, name: &'a [u8]) -> impl Iterator<Item = &'a Member> {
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
                    member => found.push(member),
                }
            }
        }
        found.into_iter()
    }
    /// The hosts and the users of a netgroup, with those of the groups in it, as
    /// far as they are for this domain.
    fn pairs<'a>(&'a self, name: &'a [u8]) -> impl Iterator<Item = (&'a [u8], &'a [u8])> {
        self.members(name).filter_map(|member| match member {
            Member::Triple([host, user, domain]) => {
                let is_ours = domain.is_empty() || self.domain.iter().all(|own| own == domain);
                is_ours.then_some((&host[..], &user[..]))
            }
            _ => None,
        })
    }
    /// Whether a netgroup has a triple for this host and this user. A field that is
    /// not known, or does not count, matches.
    pub fn has(&self, name: &[u8], host: impl Fn(&[u8]) -> bool, own: Option<&[u8]>) -> bool {
        let user = |user: &[u8]| user.is_empty() || own.is_none_or(|own| own == user);
        self.pairs(name).any(|(h, u)| user(u) && (h.is_empty() || host(h)))
    }
    pub fn hosts<'a>(&'a self, name: &'a [u8]) -> Vec<&'a [u8]> {
        self.pairs(name).map(|(host, _)| host).collect()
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
    let damaged = ["admins", "half", "nested", "missing"].map(|name| groups.is_damaged(name.as_bytes()));
    assert_eq!(damaged, [false, true, false, false]);
    let cut = Netgroups::parse(b"in half\nhalf (,ann,) (,bo\n\0", None);
    assert!(cut.is_damaged(b"in") && cut.is_damaged(b"missing") && cut.has(b"in", |_| true, Some(b"ann")));
    for (domain, ann) in [("other.dom", true), ("my.dom", false)] {
        let groups = Netgroups::parse(text, Some(domain.into()));
        let has = |name: &[u8]| groups.has(name, |_| true, Some(b"ann"));
        assert_eq!((has(b"dom"), has(b"admins")), (ann, true));
    }
}
