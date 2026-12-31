//! The names that a machine has without a line in the hosts file, as nss-myhostname(8) describes
//! them: its own, whatever hostname(1) made of it, and localhost. What the page leaves open goes
//! as Debian 13's getent(1) shows it.
use crate::{
    gateway::{gateways, Gateway},
    Family,
};
use std::{
    cell::OnceCell,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
};

const LOCALHOST: &[u8] = b"localhost";
/// The routers of the default routes.
const GATEWAY: &[u8] = b"_gateway";
/// The addresses of this machine that these routers see.
const OUTBOUND: &[u8] = b"_outbound";
/// What stands for the machine where it has no address of its own.
const SPARE: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

pub struct Machine {
    name: Vec<u8>,
    /// Its addresses but for the loopback ones, those of a link last. The ports are zeros.
    own: OnceCell<Vec<SocketAddr>>,
    routers: OnceCell<Vec<SocketAddr>>,
}
impl Machine {
    pub fn here() -> Self {
        let name = bu_sys::system_fields().map(|fields| fields[1].as_encoded_bytes().to_vec());
        Self { name: name.unwrap_or_default(), own: OnceCell::new(), routers: OnceCell::new() }
    }
    /// The routers by their metric.
    fn routers(&self) -> &[SocketAddr] {
        self.routers.get_or_init(|| once(gateways().into_iter().map(|router| router.address)))
    }
    fn own(&self) -> &[SocketAddr] {
        self.own.get_or_init(|| {
            let all = bu_sys::network_interfaces().unwrap_or_default().into_iter();
            let all = all.filter(|entry| !entry.address.is_loopback()).map(|entry| match entry.address {
                IpAddr::V6(ip) if ip.is_unicast_link_local() => {
                    let zone = bu_sys::icmp6::interface_index(entry.name.as_encoded_bytes());
                    SocketAddrV6::new(ip, 0, 0, zone.unwrap_or(0)).into()
                }
                ip => (ip, 0).into(),
            });
            let mut all: Vec<SocketAddr> = all.collect();
            all.sort_by_key(|address| match address.ip() {
                IpAddr::V4(ip) => ip.is_link_local(),
                IpAddr::V6(ip) => ip.is_unicast_link_local(),
            });
            all
        })
    }
    /// The canonical name behind one of these names, and its addresses. As in the original, the
    /// letters of localhost and of the routes can be large ones, and the machine's own name has to be exact.
    pub fn named(&self, key: &[u8], family: Family) -> Option<(Vec<u8>, Vec<SocketAddr>)> {
        let key = key.strip_suffix(b".").unwrap_or(key);
        let pick = |all: &[SocketAddr]| all.iter().copied().filter(|own| family.has(own)).collect::<Vec<_>>();
        let pair = |four: Ipv4Addr| pick(&[(Ipv6Addr::LOCALHOST, 0).into(), (four, 0).into()]);
        if is_localhost(key) {
            return Some((LOCALHOST.to_vec(), pair(Ipv4Addr::LOCALHOST)));
        }
        let route = [GATEWAY, OUTBOUND].into_iter().find(|own| own.eq_ignore_ascii_case(key));
        if let Some(name) = route {
            let found = if name == GATEWAY { pick(self.routers()) } else { pick(&once(gateways().iter().filter_map(Gateway::local))) };
            return Some((name.to_vec(), found)).filter(|(_, found)| !found.is_empty());
        }
        if key.is_empty() || key != self.name {
            return None;
        }
        let mut found = pick(self.own());
        if found.is_empty() {
            found = pair(SPARE);
        }
        Some((self.name.clone(), found))
    }
    /// The names of an address, and the addresses that share them.
    pub fn at(&self, ip: IpAddr) -> Option<(Vec<&[u8]>, Vec<IpAddr>)> {
        let own = Some(&self.name[..]).filter(|name| !name.is_empty());
        let mut names: Vec<_> = match ip {
            IpAddr::V4(Ipv4Addr::LOCALHOST) => vec![LOCALHOST],
            IpAddr::V4(SPARE) => own.into_iter().collect(),
            IpAddr::V6(Ipv6Addr::LOCALHOST) => [LOCALHOST].into_iter().chain(own).collect(),
            _ => {
                let like = |all: &[SocketAddr]| -> Vec<_> {
                    all.iter().map(SocketAddr::ip).filter(|own| own.is_ipv4() == ip.is_ipv4()).collect()
                };
                let has = |all: &Vec<IpAddr>| all.contains(&ip);
                let mine = own.and_then(|own| Some(like(self.own())).filter(has).map(|all| (vec![own], all)));
                return mine.or_else(|| Some(like(self.routers())).filter(has).map(|all| (vec![GATEWAY], all)));
            }
        };
        names.dedup();
        (!names.is_empty()).then_some((names, vec![ip]))
    }
}
/// Each address one time, in the same order.
fn once(all: impl Iterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let mut found = Vec::new();
    for address in all {
        if !found.contains(&address) {
            found.push(address);
        }
    }
    found
}
/// `localhost`, `localhost.localdomain`, and every name below them.
fn is_localhost(name: &[u8]) -> bool {
    let ends = |end: &[u8]| {
        let start = name.len().checked_sub(end.len());
        start.is_some_and(|at| name[at..].eq_ignore_ascii_case(end) && (at == 0 || name[at - 1] == b'.'))
    };
    ends(LOCALHOST) || ends(b"localhost.localdomain")
}

/// The answers of Debian 13's getent, for a machine with these addresses.
#[test]
fn the_names_of_a_machine() {
    let machine = |own: &[&str]| {
        let own: Vec<_> = own.iter().map(|ip| SocketAddr::new(ip.parse().unwrap(), 0)).collect();
        let routers = ["fe80::99", "10.1.0.1", "10.2.0.1"].map(|ip| SocketAddr::new(ip.parse().unwrap(), 0));
        Machine { name: b"newbox".to_vec(), own: OnceCell::from(own), routers: OnceCell::from(routers.to_vec()) }
    };
    let (bare, four, both) = (machine(&[]), machine(&["10.1.2.3"]), machine(&["10.1.2.3", "2001:db8::5"]));
    for (at, name, family, wanted) in [
        (&bare, "newbox", Family::Any, "newbox ::1 127.0.0.2"),
        (&bare, "newbox.", Family::V4, "newbox 127.0.0.2"),
        (&bare, "NEWBOX", Family::Any, ""),
        (&bare, "newbox.example", Family::Any, ""),
        (&bare, "", Family::Any, ""),
        (&four, "newbox", Family::Any, "newbox 10.1.2.3"),
        (&four, "newbox", Family::V6, "newbox ::1"),
        (&both, "newbox", Family::V6, "newbox 2001:db8::5"),
        (&both, "x.LocalHost", Family::Any, "localhost ::1 127.0.0.1"),
        (&both, "x.localhost.localdomain.", Family::V4, "localhost 127.0.0.1"),
        (&both, "xlocalhost", Family::Any, ""),
        (&both, "localhost6", Family::Any, ""),
        (&both, "_Gateway.", Family::Any, "_gateway fe80::99 10.1.0.1 10.2.0.1"),
        (&both, "_gateway", Family::V4, "_gateway 10.1.0.1 10.2.0.1"),
        (&both, "x._gateway", Family::Any, ""),
    ] {
        let found = at.named(name.as_bytes(), family).map(|(own, found)| {
            let found: String = found.iter().map(|address| format!(" {}", address.ip())).collect();
            String::from_utf8(own).unwrap() + &found
        });
        assert_eq!(found.unwrap_or_default(), wanted, "{name}");
    }
    for (at, ip, wanted) in [
        (&both, "::1", "localhost newbox"),
        (&both, "127.0.0.1", "localhost"),
        (&both, "127.0.0.2", "newbox"),
        (&both, "127.0.1.1", ""),
        (&both, "10.1.2.3", "newbox"),
        (&bare, "10.1.2.3", ""),
        (&both, "10.2.0.1", "_gateway"),
        (&both, "fe80::99", "_gateway"),
    ] {
        let names = at.at(ip.parse().unwrap()).map(|(names, _)| names.join(&b' '));
        assert_eq!(String::from_utf8(names.unwrap_or_default()).unwrap(), wanted, "{ip}");
    }
}
