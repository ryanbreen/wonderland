//! Who a client is behind servers that this one trusts, by the field that they add: realip, and
//! the proxies of geo.
use crate::{
    access,
    conf::{RealHeader, Rule, World},
    serve::Exchange,
};
use std::net::{IpAddr, SocketAddr};

/// An address, and its port where that is known.
pub type Real = (IpAddr, Option<u16>);

/// An address of a field, with or without a port. One of IPv6 has brackets where it has a port.
fn parse(word: &[u8]) -> Option<Real> {
    let word = std::str::from_utf8(word).ok()?;
    match word.parse() {
        Ok(address) => Some((address, None)),
        Err(_) => {
            let address: SocketAddr = word.parse().ok()?;
            (address.port() != 0).then(|| (address.ip(), Some(address.port())))
        }
    }
}
/// The client that the lines of a list name. Each server puts the address that it saw at the end
/// of the last line. The last one is that of the client, or if `is_recursive` the last one that is
/// not trusted. What stands ahead of something else than an address, anybody can have made up.
pub fn behind<'a>(
    lines: impl DoubleEndedIterator<Item = &'a [u8]>,
    trusted: &[Rule],
    is_recursive: bool,
) -> Option<Real> {
    let is_between = |byte: &u8| b" ,\t".contains(byte);
    let mut found = None;
    for line in lines.rev() {
        let mut rest = line;
        loop {
            let end = rest.iter().rposition(|byte| !is_between(byte));
            rest = &rest[..end.map_or(0, |end| end + 1)];
            let start = rest.iter().rposition(is_between);
            let (left, word) = rest.split_at(start.map_or(0, |start| start + 1));
            let Some(address) = parse(word) else {
                return found;
            };
            found = Some(address);
            if !is_recursive || access::verdict(trusted, Some(address.0)).is_none() {
                return found;
            }
            rest = left;
            if rest.iter().all(is_between) {
                break;
            }
        }
    }
    found
}

impl Exchange {
    /// The address of the client, or nothing for one of a local socket.
    pub fn address(&self) -> Option<IpAddr> {
        let own = self.link.peer.get().map(|peer| peer.ip());
        self.real.map(|real| real.0).or(own)
    }
    /// The same, as the logs show it.
    pub fn client(&self) -> String {
        match self.real {
            Some((address, _)) => address.to_string(),
            None => self.link.client(),
        }
    }
    /// The values of all lines of a field.
    pub fn lines<'a>(&'a self, name: &'a [u8]) -> Vec<&'a [u8]> {
        let is_it = move |own: &(&[u8], _)| own.0.eq_ignore_ascii_case(name);
        let lines = self.request.fields().filter(is_it);
        lines.map(|(_, value)| value).collect()
    }
    /// Have the client that a trusted server names in place of that server. This happens once,
    /// for the server or for a location.
    pub fn find_client(&mut self) {
        let settings = self.settings();
        let trusted = &settings.set_real_ip_from;
        let peer = self.link.peer.get().map(|peer| peer.ip());
        if self.real.is_some() || access::verdict(trusted, peer).is_none() {
            return;
        }
        let header = match self.config.world {
            World::Http => &*settings.real_ip_header,
            _ => &RealHeader::Proxied,
        };
        let mut lines = match header {
            RealHeader::Proxied => {
                let origin = self.link.origin.get();
                let port = |port| Some(port).filter(|port| *port != 0);
                self.real = origin.map(|origin| (origin.client.address, port(origin.client.port)));
                return;
            }
            RealHeader::Forwarded => self.lines(b"x-forwarded-for"),
            RealHeader::Named(name) => self.lines(name),
        };
        if matches!(*settings.real_ip_header, RealHeader::Named(_)) {
            lines.truncate(1);
        }
        self.real = behind(lines.into_iter(), trusted, settings.real_ip_recursive);
    }
}

#[test]
fn clients_behind_servers() {
    let trusted = [Rule {
        allows: true,
        whom: crate::conf::Whom::Net("10.0.0.0".parse().unwrap(), 8),
    }];
    let of = |lines: &[&str], is_recursive| {
        let lines = lines.iter().map(|line| line.as_bytes());
        let found = behind(lines, &trusted, is_recursive);
        found.map(|(address, port)| (address.to_string(), port.unwrap_or(0)))
    };
    let is = |address: &str, port| Some((address.to_string(), port));
    assert_eq!(of(&["1.2.3.4, 5.6.7.8:9 ,"], false), is("5.6.7.8", 9));
    assert_eq!(of(&["1.2.3.4", "[::7]:3"], false), is("::7", 3));
    assert_eq!(of(&["1.2.3.4, 10.0.0.1"], false), is("10.0.0.1", 0));
    assert_eq!(
        of(&["9.9.9.9, 1.2.3.4", "10.0.0.1"], true),
        is("1.2.3.4", 0)
    );
    assert_eq!(of(&["10.0.0.2, 10.0.0.1"], true), is("10.0.0.2", 0));
    // Nothing ahead of a word that no server wrote counts.
    assert_eq!(of(&["1.2.3.4, x, 10.0.0.1"], true), is("10.0.0.1", 0));
    assert_eq!(of(&["1.2.3.4", ""], true), None);
    assert_eq!(of(&["1.2.3.4:0"], false), None);
}
