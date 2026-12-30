//! Whether a certificate is for the server asked for (RFC 6125 section 6.4).
use super::{Certificate, Der};
use std::net::IpAddr;

/// What a certificate says about the name of a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Naming {
    /// Its subjectAltName has the name, or a pattern that fits it.
    Host(Vec<u8>),
    /// Its subjectAltName has the address.
    Address,
    /// It has no subjectAltName for servers, and this common name fits.
    Common(Vec<u8>),
    /// Its subjectAltName has only others.
    Unlike,
    /// It has no subjectAltName for servers, and this common name is another.
    Uncommon(Vec<u8>),
    /// It names no server at all.
    Nameless,
}
impl Naming {
    pub fn fits(&self) -> bool {
        matches!(self, Self::Host(_) | Self::Address | Self::Common(_))
    }
}

impl Certificate<'_> {
    /// Names in subjectAltName alone count, as RFC 9525 has it, and only if all of
    /// it can be read. The host has to be a name that RFC 1123 section 2.1 allows,
    /// which has no underscore.
    pub(super) fn matches(&self, host: &[u8]) -> bool {
        let mut names = Der(self.san.unwrap_or_default());
        while let Some(tag) = names.peek() {
            if names.read(tag).is_none() {
                return false;
            }
        }
        match self.naming(host) {
            Naming::Host(_) => !host.contains(&b'_'),
            naming => naming == Naming::Address,
        }
    }
    pub(super) fn naming(&self, host: &[u8]) -> Naming {
        naming(self.san, self.subject, host)
    }
}
/// The same from what is inside subjectAltName, and from the subject.
pub(super) fn naming(names: Option<&[u8]>, subject: &[u8], host: &[u8]) -> Naming {
    let host = host.strip_suffix(b".").unwrap_or(host);
    let ip = crate::address(host);
    let mut names = Der(names.unwrap_or_default());
    let mut servers = false;
    while let Some(tag) = names.peek() {
        let Some(value) = names.read(tag) else {
            return Naming::Unlike;
        };
        servers |= matches!(tag, 0x82 | 0x87);
        let same = match (tag, ip) {
            (0x82, None) if fits(value, host) => return Naming::Host(value.to_vec()),
            (0x87, Some(IpAddr::V4(own))) => own.octets() == value,
            (0x87, Some(IpAddr::V6(own))) => own.octets() == value,
            _ => false,
        };
        if same {
            return Naming::Address;
        }
    }
    if servers {
        return Naming::Unlike;
    }
    match common(subject) {
        Some(name) if fits(name, host) => Naming::Common(name.to_vec()),
        Some(name) => Naming::Uncommon(name.to_vec()),
        None => Naming::Nameless,
    }
}
/// The last common name of a subject.
fn common(subject: &[u8]) -> Option<&[u8]> {
    let mut names = Der::sequence(subject)?;
    let mut last = None;
    while names.peek().is_some() {
        let mut set = Der(names.read(49)?);
        while set.peek().is_some() {
            let mut pair = set.seq()?;
            if pair.oid()? == [85, 4, 3] {
                // UTF-8, printable, Latin-1, or ASCII.
                let kind = pair.peek().filter(|tag| matches!(tag, 12 | 19 | 20 | 22));
                last = pair.read(kind?);
            }
        }
    }
    last
}

// Allow only a single, complete leftmost wildcard, with two labels after it.
fn fits(pattern: &[u8], host: &[u8]) -> bool {
    if host.len() > 253
        || !host.split(|&b| b == b'.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with(b"-")
                && !part.ends_with(b"-")
                && part.iter().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || host.contains(&b':')
                })
        })
    {
        return false;
    }
    if let Some(suffix) = pattern.strip_prefix(b"*.") {
        return suffix.contains(&b'.')
            && crate::address(host).is_none()
            && host
                .splitn(2, |&b| b == b'.')
                .nth(1)
                .is_some_and(|rest| rest.eq_ignore_ascii_case(suffix));
    }
    host.eq_ignore_ascii_case(pattern)
}

#[test]
fn wildcard_is_one_complete_label() {
    assert!(fits(b"*.A.B", b"x.a.b"));
    assert!(!fits(b"*.A.B", b"A.B"));
    assert!(!fits(b"*.A.B", b"x.y.A.B"));
    assert!(!fits(b"*.B", b"x.B"));
    assert!(!fits(b"x*.A.B", b"xy.A.B"));
    assert!(!fits(b"*.0.0.1", b"127.0.0.1"));
    assert!(fits(b"::1", b"::1"));
}
