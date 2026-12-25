//! The file of known hosts. Each line has the names of hosts, or a hash of one, and
//! a key: `names kind base64`. A mark in front says that a key is revoked, or that
//! it signs certificates.
use super::{
    host::{kind, Kind},
    key,
};
use bu_cipher::{hmac, pem};

/// What the file says about the key of a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The host has this key.
    Known,
    /// The file says nothing about the host.
    Unknown,
    /// The host has other keys.
    Changed,
    /// This key is not to be trusted any more.
    Revoked,
}

struct Line {
    hosts: Vec<u8>,
    key: Vec<u8>,
    revoked: bool,
}
#[derive(Default)]
pub struct Known(Vec<Line>);

impl Known {
    pub fn read(text: &[u8]) -> Self {
        Self(text.split(|b| *b == b'\n').filter_map(line).collect())
    }
    /// The lines about a host. One without a port is about each port, but only as
    /// long as no line names this one and has a key for it. A pattern that is like any
    /// port, such as `*`, names none. A line that takes the host out does so for both
    /// of its names.
    fn about(&self, host: &str, port: u16) -> Vec<&Line> {
        let bare = host.to_ascii_lowercase();
        let whole = format!("[{bare}]:{port}");
        // A pattern that is like both of these is like any port.
        let none = ["x", "xxxxxx"].map(|port| format!("[{bare}]:{port}"));
        let mut lines = Vec::new();
        for line in &self.0 {
            let named = [&bare, &whole].map(|name| fits(&line.hosts, name.as_bytes()));
            if !named.contains(&Some(false)) && named != [None; 2] {
                lines.push((line, named[1].is_some()));
            }
        }
        let names = |hosts: &[u8]| {
            let mut patterns = hosts.split(|b| *b == b',');
            hosts.starts_with(b"|")
                || patterns.any(|one| {
                    let any = none.iter().all(|name| like(one, name.as_bytes()));
                    like(one, whole.as_bytes()) && !any
                })
        };
        let mut found = lines.iter();
        let own =
            port != 22 && found.any(|(line, whole)| *whole && !line.revoked && names(&line.hosts));
        let lines = lines.into_iter();
        lines
            .filter(|(line, exact)| !own || *exact || line.revoked)
            .map(|(line, _)| line)
            .collect()
    }
    /// The kinds of the keys that a host has.
    pub fn kinds(&self, host: &str, port: u16) -> Vec<Kind> {
        let lines = self.about(host, port).into_iter();
        let lines = lines.filter(|line| !line.revoked);
        let mut kinds: Vec<Kind> = Vec::new();
        for found in lines.filter_map(|line| kind(&line.key)) {
            if !kinds.contains(&found) {
                kinds.push(found);
            }
        }
        kinds
    }
    pub fn check(&self, host: &str, port: u16, key: &[u8]) -> Verdict {
        let mut verdict = Verdict::Unknown;
        for line in self.about(host, port) {
            match (line.key == key, line.revoked) {
                (true, true) => return Verdict::Revoked,
                (true, false) => verdict = Verdict::Known,
                (false, false) if verdict == Verdict::Unknown => verdict = Verdict::Changed,
                _ => {}
            }
        }
        verdict
    }
}
fn line(text: &[u8]) -> Option<Line> {
    let text = text.trim_ascii();
    let split = |text: &'_ [u8]| -> Option<(Vec<u8>, Vec<u8>)> {
        let at = text.iter().position(u8::is_ascii_whitespace)?;
        Some((text[..at].to_vec(), text[at..].trim_ascii_start().to_vec()))
    };
    let (mut hosts, mut rest) = split(text)?;
    let mut revoked = false;
    match hosts.first()? {
        b'#' => return None,
        b'@' => {
            // A key that signs certificates is not the key of a host.
            if hosts != b"@revoked" {
                return None;
            }
            revoked = true;
            (hosts, rest) = split(&rest)?;
        }
        _ => {}
    }
    Some(Line {
        hosts,
        key: key::line(&rest)?,
        revoked,
    })
}
/// Whether a list of names has this one, if it is about it at all. A name that a `!`
/// begins takes the host out again.
fn fits(list: &[u8], name: &[u8]) -> Option<bool> {
    if let Some(hashed) = list.strip_prefix(b"|1|") {
        let mut parts = hashed.split(|b| *b == b'|').map(pem::decode);
        let (salt, sum) = (parts.next().flatten()?, parts.next().flatten()?);
        return (hmac(160, &salt, name) == sum).then_some(true);
    }
    let mut found = None;
    for pattern in list.split(|b| *b == b',') {
        match pattern.strip_prefix(b"!") {
            Some(pattern) if like(pattern, name) => return Some(false),
            None if like(pattern, name) => found = Some(true),
            _ => {}
        }
    }
    found
}
/// Whether a name is like a pattern, in which `*` stands for any text and `?` for
/// one letter.
fn like(pattern: &[u8], name: &[u8]) -> bool {
    let (mut at, mut from) = (0, 0);
    // Where the last star is, and what it stands for so far.
    let mut star = None;
    while from < name.len() {
        match pattern.get(at) {
            Some(b'*') => {
                star = Some((at + 1, from));
                at += 1;
            }
            Some(b) if *b == b'?' || b.eq_ignore_ascii_case(&name[from]) => {
                at += 1;
                from += 1;
            }
            _ => match star {
                Some((after, taken)) => {
                    star = Some((after, taken + 1));
                    (at, from) = (after, taken + 1);
                }
                None => return false,
            },
        }
    }
    pattern[at..].iter().all(|b| *b == b'*')
}

#[test]
fn patterns() {
    for (list, name, want) in [
        ("a.example", "a.example", true),
        ("A.Example", "a.example", true),
        ("a.example", "b.example", false),
        ("b.example,a.example", "a.example", true),
        ("*.example", "a.b.example", true),
        ("*.example", "example", false),
        ("*", "anything", true),
        ("h?st", "host", true),
        ("h?st", "hst", false),
        ("*a*b", "xaxbxab", true),
        ("*a*b", "xaxbxa", false),
        ("*.example,!b.example", "a.example", true),
        ("!b.example,*.example", "b.example", false),
        ("[h]:2222", "[h]:2222", true),
        ("", "h", false),
    ] {
        assert_eq!(
            fits(list.as_bytes(), name.as_bytes()) == Some(true),
            want,
            "{list} {name}"
        );
    }
}
