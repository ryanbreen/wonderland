//! Who may send through the mail server: /etc/mail/relay-domains, /etc/mail/access, and the
//! names of the clients.
use crate::{address, relay::Reply, settings::Settings};
use std::{
    fs, io,
    net::{IpAddr, Ipv6Addr},
    path::Path,
};

pub const RELAYS: &str = "/etc/mail/relay-domains";
const ACCESS: &str = "/etc/mail/access";

/// The other end of a connection.
#[derive(Clone, Debug, Default)]
pub struct Peer {
    /// None for a program of this host that talks over a pipe.
    pub ip: Option<IpAddr>,
    /// The name that its address has, and whether the name leads back to the address.
    pub name: Option<Vec<u8>>,
    pub sure: bool,
    /// The account of a program of this host.
    pub user: Option<Vec<u8>>,
}
impl Peer {
    pub fn shown(&self) -> String {
        let Some(ip) = self.ip else {
            return "localhost".into();
        };
        let ip = literal(ip);
        match &self.name {
            Some(name) => {
                let doubt = if self.sure { "" } else { " (may be forged)" };
                format!("{} {ip}{doubt}", String::from_utf8_lossy(name))
            }
            None => ip,
        }
    }
}
pub fn literal(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(ip) => format!("[{ip}]"),
        IpAddr::V6(ip) => format!("[IPv6:{ip}]"),
    }
}

/// What the table says about somebody.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Fine,
    Relay,
    /// Take the message, and forget it.
    Discard,
    Refuse(Reply),
}

/// One line of the table: its tag in small letters, whom it is about, and what holds for them.
type Entry = (Vec<u8>, Vec<u8>, Option<Verdict>);

/// Both files, or why one of them cannot be read. Nobody gets in then who might be shut out.
#[derive(Debug, Default)]
pub struct Policy {
    /// Whom the server relays for: names and addresses of clients, and domains of recipients, each with
    /// all that is in it.
    relays: Vec<Vec<u8>>,
    /// The domains of others that it takes mail for, and nothing that is in them. No client is asked
    /// about here: whoever has a name in such a domain is a stranger.
    takes: Vec<Vec<u8>>,
    entries: Vec<Entry>,
}

impl Policy {
    pub fn read(set: &Settings) -> Result<Self, Reply> {
        Self::of(set, Path::new(RELAYS), Path::new(ACCESS))
    }
    pub fn of(set: &Settings, relays: &Path, access: &Path) -> Result<Self, Reply> {
        let (relays, all) = set.relays.read(Some(relays));
        let (takes, whole) = set.hosts.read(None);
        all.and(whole)?;
        let access = match fs::read(access) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(address::unread(access, &e)),
        };
        let small = |names: Vec<Vec<u8>>| names.iter().map(|name| name.to_ascii_lowercase()).collect();
        Ok(Self { relays: small(relays), takes: small(takes), ..Self::parse(b"", &access) })
    }

    pub fn parse(relays: &[u8], access: &[u8]) -> Self {
        let lines = |text: &[u8]| -> Vec<Vec<u8>> {
            text.split(|&b| b == b'\n')
                .map(|line| line.trim_ascii().to_vec())
                .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
                .collect()
        };
        let relays = lines(relays).into_iter().map(|line| {
            let end = line.iter().position(|&b| b == b'#').unwrap_or(line.len());
            line[..end].trim_ascii().to_ascii_lowercase()
        });
        let entry = |line: Vec<u8>| {
            let end = line.iter().position(u8::is_ascii_whitespace).unwrap_or(line.len());
            let (key, value) = line.split_at(end);
            let key = key.to_ascii_lowercase();
            let tags = [&b"connect:"[..], b"from:", b"to:"];
            let tag = tags.into_iter().find(|tag| key.starts_with(tag));
            // The table has more tags than these, and a line without one counts for all three.
            let other = key.iter().position(|&b| b == b':').filter(|_| {
                tag.is_none() && !key.starts_with(b"ipv6:")
            });
            let tag = tag.unwrap_or(&key[..other.map_or(0, |at| at + 1)]);
            (tag.to_vec(), key[tag.len()..].to_vec(), verdict(value.trim_ascii()))
        };
        Self {
            relays: relays.collect(),
            takes: Vec::new(),
            entries: lines(access).into_iter().map(entry).collect(),
        }
    }

    fn find(&self, tag: &[u8], keys: &[Vec<u8>]) -> Option<Verdict> {
        // The closest name comes first, and SKIP ends the search.
        keys.iter().find_map(|key| {
            let entry = |tag: &[u8]| self.entries.iter().find(|(t, k, _)| t == tag && k == key);
            entry(tag).or_else(|| entry(b""))
        })?.2.clone()
    }

    /// Whether a client may be here at all, and whether it may send to everybody.
    pub fn client(&self, peer: &Peer) -> Verdict {
        let Some(ip) = peer.ip else {
            return Verdict::Relay;
        };
        let networks = networks(ip);
        let name = peer.name.as_deref().map(domains).unwrap_or_default();
        // A name that does not lead back proves nothing, and still shuts its owner out.
        let named = self.find(b"connect:", &name);
        let named = named.filter(|found| peer.sure || matches!(found, Verdict::Refuse(_) | Verdict::Discard));
        let found = self.find(b"connect:", &networks).or(named);
        let listed = |names: &[Vec<u8>]| names.iter().any(|name| self.relays.contains(name));
        match found {
            Some(found @ (Verdict::Refuse(_) | Verdict::Discard)) => found,
            Some(Verdict::Relay) => Verdict::Relay,
            _ if ip.is_loopback() || listed(&networks) || peer.sure && listed(&name) => Verdict::Relay,
            _ => Verdict::Fine,
        }
    }

    /// What holds for a sender.
    pub fn sender(&self, address: &[u8]) -> Option<Verdict> {
        self.find(b"from:", &people(address))
    }

    /// What holds for a recipient. Relay means that this server takes mail for that domain from
    /// everybody.
    pub fn recipient(&self, address: &[u8]) -> Option<Verdict> {
        let keys = people(address);
        let found = self.find(b"to:", &keys);
        let domain = address.rsplit(|&b| b == b'@').next().unwrap_or_default().to_ascii_lowercase();
        let listed = keys.iter().any(|key| self.relays.contains(key)) || self.takes.contains(&domain);
        match found {
            None | Some(Verdict::Fine) if listed => Some(Verdict::Relay),
            found => found,
        }
    }
}

/// The third column. SKIP has no verdict.
fn verdict(value: &[u8]) -> Option<Verdict> {
    let refuse = |code, text: &str| Some(Verdict::Refuse(Reply::ours(code, text)));
    let text = String::from_utf8_lossy(value).into_owned();
    match text.as_str() {
        "OK" | "FRIEND" => return Some(Verdict::Fine),
        "RELAY" => return Some(Verdict::Relay),
        "DISCARD" => return Some(Verdict::Discard),
        "SKIP" => return None,
        _ => {}
    }
    let mut rest = text.strip_prefix("ERROR:").unwrap_or(&text).trim();
    let mut status = "";
    if let Some((head, tail)) = rest.split_once(':') {
        if head.split('.').count() == 3 && head.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            (status, rest) = (head, tail);
        }
    }
    let rest = rest.trim().trim_matches('"');
    let (code, words) = rest.split_once(' ').unwrap_or((rest, ""));
    match code.parse::<u16>() {
        Ok(code @ 400..=599) if words.starts_with(status) => refuse(code, words),
        Ok(code @ 400..=599) => refuse(code, &format!("{status} {words}")),
        // REJECT, and whatever else is not known: a line that is there is meant to keep out.
        _ => refuse(550, "5.7.1 Access denied"),
    }
}

/// A domain and those that it is in, the longest first.
fn domains(name: &[u8]) -> Vec<Vec<u8>> {
    let mut rest = name.strip_suffix(b".").unwrap_or(name).to_ascii_lowercase();
    let mut out = Vec::new();
    while !rest.is_empty() {
        out.push(rest.clone());
        match rest.iter().position(|&b| b == b'.') {
            Some(dot) => rest = rest.split_off(dot + 1),
            None => break,
        }
    }
    out
}

/// The keys that an address of a person has: itself, its name at any host, and its domains.
fn people(address: &[u8]) -> Vec<Vec<u8>> {
    let address = address.to_ascii_lowercase();
    let at = address.iter().rposition(|&b| b == b'@');
    let mut keys = vec![address.clone()];
    if let Some(at) = at {
        keys.push(address[..=at].to_vec());
        let domain = &address[at + 1..];
        let bare = domain.strip_prefix(b"[").and_then(|d| d.strip_suffix(b"]"));
        match bare.and_then(|bare| bu_inet::parse_ip(bare.strip_prefix(b"ipv6:").unwrap_or(bare))) {
            Some(ip) => {
                keys.push(domain.to_vec());
                keys.extend(networks(ip));
            }
            None => keys.extend(domains(domain)),
        }
    } else {
        keys.push([&address[..], b"@"].concat());
    }
    keys
}

/// An address and the networks that it is in, as the files write them: 192.0.2.1, 192.0.2,
/// 192.0, and 192, or IPv6: and fewer and fewer groups.
fn networks(ip: IpAddr) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut parts = |parts: Vec<String>, sign: &str, start: &str| {
        for count in (1..=parts.len()).rev() {
            out.push(format!("{start}{}", parts[..count].join(sign)).into_bytes());
        }
    };
    match ip {
        IpAddr::V4(ip) => parts(ip.octets().iter().map(u8::to_string).collect(), ".", ""),
        IpAddr::V6(ip) => {
            let groups = |ip: Ipv6Addr| ip.segments().iter().map(|g| format!("{g:x}")).collect();
            parts(groups(ip), ":", "ipv6:");
            // The short form of the whole address.
            out.push(format!("ipv6:{ip}").into_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(ip: &str, name: &str, sure: bool) -> Peer {
        Peer {
            ip: Some(ip.parse().unwrap()),
            name: (!name.is_empty()).then(|| name.into()),
            sure,
            user: None,
        }
    }

    #[test]
    fn strangers_send_nothing_on() {
        let none = Policy::parse(b"", b"");
        assert_eq!(none.client(&peer("192.0.2.1", "", false)), Verdict::Fine);
        assert_eq!(none.client(&peer("127.0.0.1", "", false)), Verdict::Relay);
        assert_eq!(none.client(&Peer::default()), Verdict::Relay);
        assert_eq!(none.recipient(b"x@far.example"), None);
    }

    #[test]
    fn those_who_are_listed_do() {
        let relays = b"# ours\nExample.org # all of it\n198.51.100\nIPv6:2001:db8:1\n";
        let policy = Policy::parse(relays, b"");
        let relay = |ip, name, sure| policy.client(&peer(ip, name, sure)) == Verdict::Relay;
        assert!(relay("192.0.2.1", "a.b.EXAMPLE.org", true));
        // Whoever has an address decides about its name.
        assert!(!relay("192.0.2.1", "a.example.org", false));
        assert!(!relay("192.0.2.1", "badexample.org", true));
        assert!(relay("198.51.100.7", "", false) && !relay("198.51.10.7", "", false));
        assert!(relay("2001:db8:1::5", "", false) && !relay("2001:db8:10::5", "", false));
        assert_eq!(policy.recipient(b"x@sub.example.org"), Some(Verdict::Relay));
        assert_eq!(policy.recipient(b"x@notexample.org"), None);
    }

    #[test]
    fn the_table_decides() {
        let table = b"Connect:192.0.2\tREJECT\nConnect:192.0.2.9 SKIP\nConnect:bad.example REJECT\n\
            Connect:friend.example RELAY\nFrom:spam@ DISCARD\nFrom:far.example ERROR:\"550 not you\"\n\
            From:ann@far.example OK\nTo:gone@here.example ERROR:5.2.1:\"450 5.2.1 later\"\n\
            To:second.example RELAY\nGreetPause:192.0.2.8 5000\nold.example REJECT\n";
        let policy = Policy::parse(b"", table);
        let refused = |verdict| matches!(verdict, Some(Verdict::Refuse(_)));
        let client = |ip, name, sure| policy.client(&peer(ip, name, sure));
        assert!(refused(Some(client("192.0.2.8", "", false))));
        assert_eq!(client("192.0.2.9", "", false), Verdict::Fine);
        assert_eq!(client("203.0.113.1", "x.friend.example", true), Verdict::Relay);
        assert_eq!(client("203.0.113.1", "x.friend.example", false), Verdict::Fine);
        assert!(refused(Some(client("203.0.113.1", "x.bad.example", false))));
        assert!(refused(Some(client("203.0.113.1", "old.example", true))));
        assert_eq!(policy.sender(b"Spam@any.example"), Some(Verdict::Discard));
        assert_eq!(policy.sender(b"ann@far.example"), Some(Verdict::Fine));
        let Some(Verdict::Refuse(reply)) = policy.sender(b"bob@mx.far.example") else {
            panic!("bob is refused");
        };
        assert_eq!((reply.code, reply.text.as_str()), (550, "not you"));
        let Some(Verdict::Refuse(reply)) = policy.recipient(b"gone@here.example") else {
            panic!("gone is refused");
        };
        assert_eq!(reply.code, 450);
        assert_eq!(policy.recipient(b"x@second.example"), Some(Verdict::Relay));
        // The tag Connect does not open the way to a domain, and To not the way from it.
        assert_eq!(policy.recipient(b"x@friend.example"), None);
        assert_eq!(client("203.0.113.1", "second.example", true), Verdict::Fine);
    }
}
