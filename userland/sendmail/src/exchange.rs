//! Which hosts take the mail of a domain (RFC 5321, section 5.1, and RFC 7505).
use crate::relay::Reply;
use std::{io, time::Duration};

/// What the name servers say about a name and a type.
pub enum Said {
    /// The data of the records, as text. None are there when the name has other types only.
    Found(Vec<Vec<u8>>),
    /// There is no such name.
    Nobody,
}
const MX: u16 = 15;
/// How many hosts of a domain are tried.
const MOST: usize = 10;

/// Ask the name servers of this host.
pub fn ask(name: &[u8], kind: u16) -> io::Result<Said> {
    let rules = bu_inet::stub::resolver();
    let first = rules.servers.first().copied();
    let mut client = bu_dns::Client {
        server: first.ok_or_else(|| io::Error::other("no name server"))?,
        timeout: Duration::from_secs(rules.timeout.unwrap_or(5).clamp(1, 30)),
        tcp: false,
        edns: false,
        signed: false,
    };
    let tries = rules.attempts.unwrap_or(2).clamp(1, 5);
    let mut last = io::Error::other("no answer");
    for _ in 0..tries {
        for &server in &rules.servers {
            client.server = server;
            match client.ask(name, kind, true) {
                Ok(reply) => match reply.flags & 15 {
                    0 => {
                        let records = reply.records.into_iter();
                        let own = records.filter(|r| r.section == 0 && r.ty == kind);
                        return Ok(Said::Found(own.map(|r| r.data).collect()));
                    }
                    3 => return Ok(Said::Nobody),
                    code => last = io::Error::other(format!("the name server fails with {code}")),
                },
                Err(e) => last = e,
            }
        }
    }
    Err(last)
}

/// A name that nobody can mistake for the text of a command, an address, or an option.
pub fn is_domain(name: &[u8]) -> bool {
    let name = name.strip_suffix(b".").unwrap_or(name);
    let label = |label: &[u8]| {
        (1..=63).contains(&label.len())
            && !label.starts_with(b"-")
            && label.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    name.len() <= 253 && name.split(|&b| b == b'.').all(label)
}

/// The hosts that take the mail of a domain, the best one first. `own` tells the names of this
/// host, which hands a message on only to those that come before it.
pub fn hosts(
    domain: &[u8],
    own: impl Fn(&[u8]) -> bool,
    ask: impl Fn(&[u8], u16) -> io::Result<Said>,
) -> Result<Vec<Vec<u8>>, Reply> {
    if let Some(inner) = domain.strip_prefix(b"[").and_then(|d| d.strip_suffix(b"]")) {
        let bare = match inner.get(..5) {
            Some(tag) if tag.eq_ignore_ascii_case(b"IPv6:") => &inner[5..],
            _ => inner,
        };
        return match bu_inet::parse_ip(bare) {
            Some(_) => Ok(vec![bare.to_vec()]),
            None => Err(Reply::ours(553, "5.1.2 a wrong address in brackets")),
        };
    }
    let shown = String::from_utf8_lossy(domain).into_owned();
    if !is_domain(domain) {
        return Err(Reply::ours(553, &format!("5.1.2 {shown} is no domain")));
    }
    let nobody = || Reply::ours(550, &format!("5.1.2 Host unknown (Name server: {shown}: host not found)"));
    let failed = |e: io::Error| {
        let why = bu_diag::file_error(&e);
        Reply::ours(451, &format!("4.4.3 {shown}: {why}"))
    };
    let records = match ask(domain, MX).map_err(failed)? {
        Said::Nobody => return Err(nobody()),
        Said::Found(records) => records,
    };
    let mut found: Vec<(u16, Vec<u8>)> = Vec::new();
    for record in &records {
        let mut words = record.split(|&b| b == b' ');
        let rank = words.next().and_then(|n| std::str::from_utf8(n).ok()?.parse().ok());
        let name = words.next().unwrap_or_default();
        let name = name.strip_suffix(b".").unwrap_or(name).to_ascii_lowercase();
        if let Some(rank) = rank.filter(|_| name.is_empty() || is_domain(&name)) {
            found.push((rank, name));
        }
    }
    if found.is_empty() {
        // Without such records the domain is the host itself, if it has an address.
        let mut there = false;
        for kind in [1, 28] {
            match ask(domain, kind) {
                Ok(Said::Found(records)) => there |= !records.is_empty(),
                Ok(Said::Nobody) => {}
                Err(e) => return Err(failed(e)),
            }
            if there {
                return Ok(vec![domain.to_vec()]);
            }
        }
        return Err(nobody());
    }
    if found.iter().all(|(_, name)| name.is_empty()) {
        return Err(Reply::ours(556, &format!("5.1.10 {shown} takes no mail")));
    }
    found.retain(|(_, name)| !name.is_empty());
    let own = found.iter().filter(|(_, name)| own(name)).map(|(rank, _)| *rank).min();
    if let Some(own) = own {
        found.retain(|(rank, _)| *rank < own);
        if found.is_empty() {
            let text = format!("5.4.6 {shown}: the mail of this domain leads back to this host");
            return Err(Reply::ours(554, &text));
        }
    }
    // Hosts of the same rank share the load.
    use std::hash::{BuildHasher, RandomState};
    let order = RandomState::new();
    found.sort_by_key(|(rank, name)| (*rank, order.hash_one(name)));
    found.dedup_by(|a, b| a.1 == b.1);
    found.truncate(MOST);
    Ok(found.into_iter().map(|(_, name)| name).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(name: &[u8], kind: u16) -> io::Result<Said> {
        let mx: &[&str] = match (name, kind) {
            (b"far.example", 15) => &["20 b.far.example.", "10 a.far.example.", "30 c.far.example.", "5 -bad."],
            (b"none.example", 15) => &["0 ."],
            (b"back.example", 15) => &["10 a.far.example.", "20 me.example.", "20 b.far.example."],
            (b"mine.example", 15) => &["10 me.example."],
            (b"host.example", 1) => &["192.0.2.1"],
            (b"six.example", 28) => &["2001:db8::1"],
            (b"late.example", _) => return Err(io::ErrorKind::TimedOut.into()),
            (b"gone.example", _) => return Ok(Said::Nobody),
            _ => &[],
        };
        Ok(Said::Found(mx.iter().map(|r| r.as_bytes().to_vec()).collect()))
    }

    #[test]
    fn hosts_come_in_order() {
        let find = |domain: &str| {
            let own = |name: &[u8]| name == b"me.example";
            let found = hosts(domain.as_bytes(), own, records);
            found.map(|all| String::from_utf8(all.join(&b' ')).unwrap()).map_err(|reply| reply.code)
        };
        assert_eq!(find("far.example").unwrap(), "a.far.example b.far.example c.far.example");
        // Only those before this host, or a message goes in a circle.
        assert_eq!(find("back.example").unwrap(), "a.far.example");
        assert_eq!(find("mine.example"), Err(554));
        assert_eq!(find("host.example").unwrap(), "host.example");
        assert_eq!(find("six.example").unwrap(), "six.example");
        assert_eq!(find("[192.0.2.7]").unwrap(), "192.0.2.7");
        assert_eq!(find("[IPv6:2001:db8::7]").unwrap(), "2001:db8::7");
        assert_eq!(find("none.example"), Err(556));
        assert_eq!(find("bare.example"), Err(550));
        assert_eq!(find("gone.example"), Err(550));
        assert_eq!(find("late.example"), Err(451));
        for wrong in ["", "a b", "-x.example", "a..b", "x\r\nRSET", "[a.example]", "\u{e9}.example"] {
            assert_eq!(find(wrong), Err(553), "{wrong}");
        }
    }
}
