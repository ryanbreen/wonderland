//! The servers to ask: from operands and files, with networks taken apart.
use super::{fatal, why, Result};
use bu_inet::Family;
use bu_ssh::config;
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::unix::ffi::OsStrExt,
    path::Path,
    vec,
};

/// A server.
#[derive(Debug, PartialEq, Eq)]
pub struct Place {
    /// Where it can be, the first one first.
    pub addresses: Vec<String>,
    pub names: Vec<String>,
}
/// The addresses of a network that are still to come.
struct Net {
    six: bool,
    next: u128,
    last: u128,
}
pub struct Places {
    lines: vec::IntoIter<Vec<u8>>,
    /// The networks and servers of the line at hand.
    nets: vec::IntoIter<Net>,
    net: Option<Net>,
    family: Family,
}

/// The first and the last address of a network, as ADDRESS/BITS.
fn network(text: &str) -> Option<Net> {
    let (address, bits) = text.split_once('/')?;
    let plain = !bits.is_empty() && bits.bytes().all(|byte| byte.is_ascii_digit());
    let bits: u32 = plain.then(|| bits.parse().ok())??;
    let ip = address.parse::<IpAddr>().ok();
    // The last parts of an IPv4 network can be left out, as in 192.168.16/28.
    let short = || {
        let parts = address.split('.').count();
        let digits = address
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.');
        let whole = format!("{address}{}", ".0".repeat(4usize.checked_sub(parts)?));
        digits
            .then(|| whole.parse::<Ipv4Addr>().ok())?
            .map(IpAddr::V4)
    };
    let (six, value, size) = match ip.or_else(short)? {
        IpAddr::V4(ip) => (false, u128::from(u32::from(ip)), 32),
        IpAddr::V6(ip) => (true, u128::from(ip), 128),
    };
    let free = u32::checked_sub(size, bits)?;
    let mask = 1u128.checked_shl(free).map_or(u128::MAX, |size| size - 1);
    Some(Net {
        six,
        next: value & !mask,
        last: value | mask,
    })
}
fn list(text: &str) -> Vec<String> {
    let items = text.split(',').filter(|item| !item.is_empty());
    items.map(str::to_owned).collect()
}

impl Places {
    pub fn new(operands: &[Vec<u8>], files: &[Vec<u8>], family: Family) -> Result<Self> {
        let mut lines = Vec::new();
        for file in files {
            let mut text = Vec::new();
            let done = if file == b"-" {
                io::stdin().read_to_end(&mut text).map(|_| ())
            } else {
                fs::read(Path::new(OsStr::from_bytes(file))).map(|all| text = all)
            };
            done.map_err(|error| {
                let name = config::shown(file);
                fatal(&format!("ssh-keyscan: {name}: {}", why(&error)))
            })?;
            for line in text.split(|byte| *byte == b'\n') {
                let line = line.split(|byte| *byte == b'#').next().unwrap_or_default();
                lines.push(line.to_vec());
            }
        }
        lines.extend(operands.iter().cloned());
        lines.retain(|line| !line.trim_ascii().is_empty());
        Ok(Self {
            lines: lines.into_iter(),
            nets: Vec::new().into_iter(),
            net: None,
            family,
        })
    }
}
impl Iterator for Places {
    type Item = Place;
    fn next(&mut self) -> Option<Place> {
        loop {
            if let Some(net) = &mut self.net {
                let ip = match net.six {
                    true => Ipv6Addr::from(net.next).to_string(),
                    false => Ipv4Addr::from(net.next as u32).to_string(),
                };
                let place = Place {
                    names: vec![ip.clone()],
                    addresses: vec![ip],
                };
                match net.next == net.last {
                    true => self.net = None,
                    false => net.next += 1,
                }
                return Some(place);
            }
            if let Some(net) = self.nets.next() {
                self.net = Some(net);
                continue;
            }
            let line = self.lines.next()?;
            let line = String::from_utf8_lossy(&line).trim().to_owned();
            let (addresses, names) = match line.split_once(|c: char| c.is_ascii_whitespace()) {
                Some((addresses, names)) => (list(addresses), Some(list(names.trim()))),
                None => (list(&line), None),
            };
            let mut nets = Vec::new();
            let mut single = Vec::new();
            for address in addresses {
                // Names belong to one server, and not to a network.
                match network(&address).filter(|_| names.is_none()) {
                    Some(net) => nets.push(net),
                    None => single.push(address),
                }
            }
            // A network of the other family has nothing to ask.
            nets.retain(|net| {
                !matches!(
                    (self.family, net.six),
                    (Family::V4, true) | (Family::V6, false)
                )
            });
            self.nets = nets.into_iter();
            if !single.is_empty() {
                return Some(Place {
                    names: names.unwrap_or_else(|| single.clone()),
                    addresses: single,
                });
            }
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let none = self.net.is_none() && self.nets.len() == 0 && self.lines.len() == 0;
        (0, none.then_some(0))
    }
}

#[test]
fn a_network_is_taken_apart() {
    let words = [
        &b"10.1.2/30"[..],
        b"fe80::ff/127,web",
        b"a,1.2.3.4/9 n,m",
        b"0.0.0.0/33",
        b"1.2.3.4/x",
    ];
    let words = words.map(<[u8]>::to_vec);
    let places = Places::new(&words, &[], Family::Any)
        .ok()
        .into_iter()
        .flatten();
    let text: Vec<_> = places
        .map(|place| format!("{} {}", place.addresses.join("+"), place.names.join("+")))
        .collect();
    assert_eq!(
        text,
        [
            "10.1.2.0 10.1.2.0",
            "10.1.2.1 10.1.2.1",
            "10.1.2.2 10.1.2.2",
            "10.1.2.3 10.1.2.3",
            "web web",
            "fe80::fe fe80::fe",
            "fe80::ff fe80::ff",
            "a+1.2.3.4/9 n+m",
            "0.0.0.0/33 0.0.0.0/33",
            "1.2.3.4/x 1.2.3.4/x",
        ]
    );
    // All of IPv6 is a network too.
    assert!(network("::/0").is_some_and(|net| net.next == 0 && net.last == u128::MAX));
}
