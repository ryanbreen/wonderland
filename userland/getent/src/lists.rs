//! /etc/aliases, the addresses that mail for a name goes to, and /etc/netgroup, groups of
//! hosts, users, and domains.
use std::{
    collections::HashSet,
    ffi::OsStr,
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
};

/// A name of /etc/aliases, and what stands behind it on its lines.
pub struct Alias<'a> {
    pub name: &'a [u8],
    lines: Vec<&'a [u8]>,
}
/// Whatever stands between commas that are not in quotes. A blank before one stays.
fn members(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut quoted = false;
    let comma = move |&b: &u8| {
        quoted ^= b == b'"';
        b == b',' && !quoted
    };
    let members = text.split(comma).map(<[u8]>::trim_ascii_start);
    members.filter(|member| !member.is_empty())
}
fn uncommented(line: &[u8]) -> &[u8] {
    let end = line.iter().position(|&b| b == b'#');
    &line[..end.unwrap_or(line.len())]
}
/// The text of a file that :include: names, which anybody can own. A pipe or a device could
/// keep the program for ever, so it has none.
fn included(name: &[u8]) -> Vec<u8> {
    let name = Path::new(OsStr::from_bytes(name.trim_ascii_end()));
    let file = (bu_sys::Entry { parent: None, name }).open_read(true, false);
    let file = file.ok().filter(|f| f.metadata().is_ok_and(|m| m.is_file()));
    file.map(whole).unwrap_or_default()
}
/// All of a file, or nothing if a part of it cannot be read: half a list can end in the middle
/// of an address.
fn whole(mut file: impl io::Read) -> Vec<u8> {
    let mut text = Vec::new();
    let read = file.read_to_end(&mut text);
    read.map(|_| text).unwrap_or_default()
}
impl<'a> Alias<'a> {
    pub fn read(data: &'a [u8]) -> Vec<Self> {
        let mut found: Vec<Self> = Vec::new();
        let mut open = false;
        for line in data.split(|&b| b == b'\n') {
            let text = uncommented(line);
            // A line that starts with a blank goes on with the one before it.
            if open && line.starts_with(b" ") || open && line.starts_with(b"\t") {
                if let Some(last) = found.last_mut() {
                    last.lines.push(text);
                }
                continue;
            }
            let text = text.trim_ascii_start();
            open = false;
            if let Some(colon) = text.iter().position(|&b| b == b':').filter(|at| *at > 0) {
                let (name, lines) = (&text[..colon], vec![&text[colon + 1..]]);
                found.push(Self { name, lines });
                open = true;
            }
        }
        found
    }
    /// The members, with those in the files that it includes. As in the original, a file does
    /// not include another one: the word stands there as it is.
    fn members(&self) -> Vec<Vec<u8>> {
        let mut found = Vec::new();
        for member in self.lines.iter().flat_map(|line| members(line)) {
            match member.strip_prefix(b":include:") {
                Some(file) => {
                    let text = included(file);
                    let lines = text.split(|&b| b == b'\n').map(uncommented);
                    found.extend(lines.flat_map(members).map(Vec::from));
                }
                None => found.push(member.to_vec()),
            }
        }
        found
    }
    /// Print it, or return false for one without a member, which counts for nothing.
    pub fn print(&self, out: &mut impl io::Write) -> io::Result<bool> {
        let members = self.members();
        if members.is_empty() {
            return Ok(false);
        }
        out.write_all(self.name)?;
        write!(out, ": {:1$}", "", 14usize.saturating_sub(self.name.len()))?;
        out.write_all(&members.join(&b", "[..]))?;
        out.write_all(b"\n")?;
        Ok(true)
    }
}

/// A host, a user, and a domain. An empty one stands for all.
pub type Triple = [Vec<u8>; 3];
/// What stands behind the first line of a netgroup.
struct Netgroup {
    triples: Vec<Triple>,
    groups: Vec<Vec<u8>>,
}
impl Netgroup {
    fn read(mut text: &[u8]) -> Self {
        let (mut triples, mut groups) = (Vec::new(), Vec::new());
        loop {
            text = text.trim_ascii_start();
            if text.is_empty() {
                break;
            }
            if let Some(rest) = text.strip_prefix(b"(") {
                let Some(end) = rest.iter().position(|&b| b == b')') else {
                    break;
                };
                let word = |field: &[u8]| {
                    let mut words = field.split(u8::is_ascii_whitespace);
                    words.find(|word| !word.is_empty()).unwrap_or_default().to_vec()
                };
                let mut fields = rest[..end].splitn(3, |&b| b == b',').map(word);
                let (Some(host), Some(user), Some(domain)) = (fields.next(), fields.next(), fields.next())
                else {
                    break;
                };
                triples.push([host, user, domain]);
                text = &rest[end + 1..];
            } else {
                let end = text.iter().position(u8::is_ascii_whitespace);
                let (name, rest) = text.split_at(end.unwrap_or(text.len()));
                groups.push(name.to_vec());
                text = rest;
            }
        }
        Self { triples, groups }
    }
}
/// The triples of a netgroup and of those in it, or None if the file does not have it.
pub fn netgroup(data: &[u8], name: &[u8]) -> Option<Vec<Triple>> {
    let mut joined = Vec::with_capacity(data.len());
    for line in data.split_inclusive(|&b| b == b'\n') {
        joined.extend(line.strip_suffix(b"\\\n").unwrap_or(line));
    }
    let find = |name: &[u8]| {
        joined.split(|&b| b == b'\n').find_map(|line| {
            let rest = line.strip_prefix(name)?;
            let blank = rest.first().is_none_or(u8::is_ascii_whitespace);
            blank.then(|| Netgroup::read(rest))
        })
    };
    if name.is_empty() {
        return None;
    }
    let first = find(name)?;
    let mut found = first.triples;
    let mut left = first.groups;
    let mut seen = HashSet::from([name.to_vec()]);
    // The last one is the first to be looked up, as in the original.
    while let Some(name) = left.pop() {
        if !seen.contains(&name) {
            if let Some(more) = find(&name) {
                found.extend(more.triples);
                left.extend(more.groups);
            }
            seen.insert(name);
        }
    }
    Some(found)
}
/// Whether a triple stands for a host, a user, and a domain. Only the user has a case.
pub fn has(triple: &Triple, keys: [&[u8]; 3]) -> bool {
    let is = |at: usize, own: &[u8]| match at {
        1 => own == keys[at],
        _ => own.eq_ignore_ascii_case(keys[at]),
    };
    let mut fields = triple.iter().enumerate();
    fields.all(|(at, own)| own.is_empty() || is(at, own))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// What the original prints for this file in the Debian 13 image.
    #[test]
    fn addresses_of_a_name() {
        let data = b"root: ann, bob@example.test\npostmaster:root\nabuse:  a,\n  b , c\nq: \"|/bin/p a\", \"a,b\"\n\
            Empty:\nnocolon\nfifteenchars123: x\ntrail: a, b,\ncomm: a # c\n\n  lead: z\nf: :include:/none\n";
        let mut out = Vec::new();
        for alias in Alias::read(data) {
            alias.print(&mut out).unwrap();
        }
        let expected = "root:           ann, bob@example.test\npostmaster:     root\nabuse:          a, b , c\n\
            q:              \"|/bin/p a\", \"a,b\"\nfifteenchars123: x\ntrail:          a, b\n\
            comm:           a \nlead:           z\n";
        assert_eq!(String::from_utf8(out).unwrap(), expected);
    }
    /// What the original prints with these files, but for the pipe, where it waits for ever.
    #[test]
    fn a_file_with_addresses_includes_no_other() {
        let folder = std::env::temp_dir().join(format!("getent-aliases-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let at = |name: &str| format!(":include:{}", folder.join(name).display());
        let own = at("self");
        std::fs::write(folder.join("self"), format!("a, {own} # c\n\nb,c\n")).unwrap();
        std::fs::write(folder.join("one"), "x, y\n").unwrap();
        let data = format!("d: q, {own}\ne: {0}, z\n  {0}\nf: {1}\ng: g\n", at("one"), at(""));
        let mut out = Vec::new();
        for alias in Alias::read(data.as_bytes()) {
            alias.print(&mut out).unwrap();
        }
        let expected = format!(
            "d:              q, a, {own} , b, c\ne:              x, y, z, x, y\ng:              g\n"
        );
        assert_eq!(String::from_utf8(out).unwrap(), expected);
        std::fs::remove_dir_all(folder).unwrap();
    }
    #[test]
    fn a_file_that_cannot_be_read_to_its_end() {
        struct Broken;
        impl io::Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("broken"))
            }
        }
        assert_eq!(whole(&b"ann, bob"[..]), b"ann, bob");
        assert_eq!(whole(io::Read::chain(&b"ann, bo"[..], Broken)), b"");
    }
    #[test]
    fn who_is_in_a_netgroup() {
        let data = b"admins (h1,ann,example.test) (h2, bob ,) \\\n(-,carl,-)\nall admins (,dora,) nested\n\
            nested (x,y,z)\nl2 l3 (a,,)\nl3 l2 (b,,)\nbad (a,b\nadmins (second,,)\n";
        let names = |name: &str| {
            let found = netgroup(data, name.as_bytes())?;
            let text = found.iter().map(|own| String::from_utf8(own.join(&b',')).unwrap());
            Some(text.collect::<Vec<_>>().join(" "))
        };
        let admins = "h1,ann,example.test h2,bob, -,carl,-";
        for (name, expected) in [
            ("admins", Some(admins)),
            ("all", Some(&format!(",dora, x,y,z {admins}")[..])),
            ("l2", Some("a,, b,,")),
            ("bad", Some("")),
            ("admin", None),
            ("", None),
        ] {
            assert_eq!(names(name).as_deref(), expected, "{name}");
        }
        let all = netgroup(data, b"all").unwrap();
        for (keys, expected) in [
            (["H1", "ann", "Example.Test"], true),
            (["h1", "ANN", "example.test"], false),
            (["h1", "bob", ""], false),
            (["h2", "bob", "any"], true),
            (["any", "dora", "any"], true),
        ] {
            let keys = keys.map(str::as_bytes);
            assert_eq!(all.iter().any(|own| has(own, keys)), expected, "{keys:?}");
        }
    }
}
