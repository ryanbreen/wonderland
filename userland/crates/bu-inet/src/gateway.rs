//! The default routes of this machine, for the names `_gateway` and `_outbound` of
//! nss-myhostname(8). The messages are those of rtnetlink(7), which Linux and Breenix have. Other
//! systems show none.
use std::net::{IpAddr, SocketAddr, SocketAddrV6, UdpSocket};

/// A router that packets go to when no other route fits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gateway {
    /// Its address, with the interface if it counts on that one alone. The port is zero.
    pub address: SocketAddr,
    /// The local address that the route itself names.
    source: Option<IpAddr>,
    metric: u32,
}

const NEW_ROUTE: u16 = 24;
const GET_ROUTE: u16 = 26;
/// NLM_F_REQUEST and NLM_F_DUMP.
const DUMP: u16 = 0x301;
const HEADER: usize = 16;
const ROUTE: usize = 12;
const MAIN: u32 = 254;
const UNICAST: u8 = 1;
/// The attributes of a route.
const INTERFACE: u16 = 4;
const VIA: u16 = 5;
const METRIC: u16 = 6;
const SOURCE: u16 = 7;
const SEVERAL: u16 = 9;
const TABLE: u16 = 15;
const OTHER_VIA: u16 = 18;

/// All of them, the one with the smallest metric first.
pub fn gateways() -> Vec<Gateway> {
    let mut found = Vec::new();
    for family in [2, 10] {
        let mut request = Vec::from(((HEADER + ROUTE) as u32).to_ne_bytes());
        request.extend([GET_ROUTE, DUMP].map(u16::to_ne_bytes).concat());
        request.extend([1u32, 0].map(u32::to_ne_bytes).concat());
        request.extend([family, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let answer = bu_sys::netcfg::netlink(bu_sys::netcfg::Netlink::Route, &request);
        found.extend(read(&answer.unwrap_or_default()));
    }
    found.sort_by_key(|own| own.metric);
    found
}
impl Gateway {
    /// The address of this machine that a packet to the router comes from.
    pub fn local(&self) -> Option<SocketAddr> {
        let zone = |ip| match (ip, self.address) {
            (IpAddr::V6(ip), SocketAddr::V6(own)) if ip.is_unicast_link_local() => {
                SocketAddrV6::new(ip, 0, 0, own.scope_id()).into()
            }
            _ => (ip, 0).into(),
        };
        if let Some(ip) = self.source {
            return Some(zone(ip));
        }
        // No packet is sent for this.
        let any: IpAddr = if self.address.is_ipv4() { [0; 4].into() } else { [0; 16].into() };
        let socket = UdpSocket::bind((any, 0)).ok()?;
        let mut to = self.address;
        to.set_port(9);
        socket.connect(to).ok()?;
        Some(zone(socket.local_addr().ok()?.ip()))
    }
}

/// The next attribute: its number, what is in it, and what comes after it.
fn next(data: &[u8]) -> Option<(u16, &[u8], &[u8])> {
    let length = usize::from(u16::from_ne_bytes(data.get(..2)?.try_into().ok()?));
    let kind = u16::from_ne_bytes(data.get(2..4)?.try_into().ok()?) & 0x3fff;
    let inside = data.get(4..length)?;
    Some((kind, inside, data.get(length.next_multiple_of(4)..).unwrap_or_default()))
}
fn number(data: &[u8]) -> Option<u32> {
    data.try_into().ok().map(u32::from_ne_bytes)
}
fn ip(data: &[u8]) -> Option<IpAddr> {
    crate::socket_from_octets(data, [0; 2]).map(|own| own.ip())
}
/// The gateways in the messages of an answer, which ends where one makes no sense.
fn read(mut data: &[u8]) -> Vec<Gateway> {
    let mut found = Vec::new();
    while let Some(length) = data.get(..4).and_then(number).map(|length| length as usize) {
        let Some(message) = data.get(..length).filter(|message| message.len() >= HEADER) else { break };
        if message[4..6] == NEW_ROUTE.to_ne_bytes() {
            found.extend(route(&message[HEADER..]).unwrap_or_default());
        }
        data = data.get(length.next_multiple_of(4)..).unwrap_or_default();
    }
    found
}
fn route(message: &[u8]) -> Option<Vec<Gateway>> {
    let (header, mut rest) = message.split_at_checked(ROUTE)?;
    let (mut table, mut metric) = (u32::from(header[4]), 0);
    let (mut source, mut hop, mut hops) = (None, Hop::default(), Vec::new());
    while let Some((kind, inside, more)) = next(rest) {
        match kind {
            TABLE => table = number(inside)?,
            METRIC => metric = number(inside)?,
            SOURCE => source = ip(inside),
            SEVERAL => hops = several(inside),
            _ => hop.take(kind, inside),
        }
        rest = more;
    }
    if header[1] != 0 || header[7] != UNICAST || table != MAIN {
        return None;
    }
    hops.push(hop);
    let found = hops.into_iter().filter_map(|hop| {
        let address: SocketAddr = match hop.via? {
            IpAddr::V6(ip) if ip.is_unicast_link_local() => SocketAddrV6::new(ip, 0, 0, hop.interface).into(),
            ip => (ip, 0).into(),
        };
        // An address of the other family cannot be where a packet to this router comes from.
        let source = source.filter(|ip| ip.is_ipv4() == address.is_ipv4());
        Some(Gateway { address, source, metric })
    });
    Some(found.collect())
}
#[derive(Default)]
struct Hop {
    interface: u32,
    via: Option<IpAddr>,
}
impl Hop {
    fn take(&mut self, kind: u16, inside: &[u8]) {
        match kind {
            INTERFACE => self.interface = number(inside).unwrap_or(0),
            VIA => self.via = ip(inside),
            // A router of the other family, after two bytes for that.
            OTHER_VIA => self.via = inside.get(2..).and_then(ip),
            _ => {}
        }
    }
}
/// The routers of a route by several: each with a header of eight bytes, whose last four are the
/// interface.
fn several(mut data: &[u8]) -> Vec<Hop> {
    let mut hops = Vec::new();
    while let Some(length) = data.get(..2).map(|own| usize::from(u16::from_ne_bytes([own[0], own[1]]))) {
        let Some(own) = data.get(..length).filter(|own| own.len() >= 8) else { break };
        let mut hop = Hop { interface: number(&own[4..8]).unwrap_or(0), via: None };
        let mut rest = &own[8..];
        while let Some((kind, inside, more)) = next(rest) {
            hop.take(kind, inside);
            rest = more;
        }
        hops.push(hop);
        data = data.get(length.next_multiple_of(4)..).unwrap_or_default();
    }
    hops
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attribute(kind: u16, data: &[u8]) -> Vec<u8> {
        let mut all = [(data.len() as u16 + 4).to_ne_bytes(), kind.to_ne_bytes()].concat();
        all.extend(data);
        all.resize(all.len().next_multiple_of(4), 0);
        all
    }
    fn message(bits: u8, table: u8, kind: u8, attributes: &[Vec<u8>]) -> Vec<u8> {
        let inside = [&[2, bits, 0, 0, table, 3, 0, kind, 0, 0, 0, 0][..], &attributes.concat()].concat();
        let mut all = Vec::from(((HEADER + inside.len()) as u32).to_ne_bytes());
        all.extend(NEW_ROUTE.to_ne_bytes());
        all.extend([0; 10]);
        [all, inside].concat()
    }
    #[test]
    fn default_routes() {
        let four = |last| [10, 1, 0, last];
        let link: std::net::Ipv6Addr = "fe80::7".parse().unwrap();
        let hop = |interface: u32, last| {
            let inside = attribute(VIA, &four(last));
            [&(inside.len() as u16 + 8).to_ne_bytes()[..], &[0, 0], &interface.to_ne_bytes(), &inside].concat()
        };
        let answer = [
            message(0, 254, 1, &[attribute(VIA, &four(1)), attribute(METRIC, &7u32.to_ne_bytes()), attribute(SOURCE, &four(3))]),
            message(0, 254, 1, &[attribute(SEVERAL, &[hop(2, 8), hop(3, 9)].concat())]),
            message(0, 254, 1, &[attribute(OTHER_VIA, &[&[10, 0][..], &link.octets()].concat()), attribute(INTERFACE, &4u32.to_ne_bytes()), attribute(SOURCE, &four(3))]),
            // One without a router, one to a network, one of another table, and one that refuses.
            message(0, 254, 1, &[attribute(INTERFACE, &4u32.to_ne_bytes())]),
            message(1, 254, 1, &[attribute(VIA, &four(4))]),
            message(0, 252, 1, &[attribute(VIA, &four(5)), attribute(TABLE, &1000u32.to_ne_bytes())]),
            message(0, 254, 7, &[attribute(VIA, &four(6))]),
        ]
        .concat();
        let found: Vec<_> = read(&answer).iter().map(|own| (own.address.to_string(), own.source, own.metric)).collect();
        let plain = |text: &str| (text.to_string(), None, 0);
        assert_eq!(
            found,
            [
                ("10.1.0.1:0".into(), Some([10, 1, 0, 3].into()), 7),
                plain("10.1.0.8:0"),
                plain("10.1.0.9:0"),
                plain("[fe80::7%4]:0"),
            ]
        );
        // Every length can be wrong.
        for at in 0..answer.len() {
            read(&answer[..at]);
            for value in [0, 1, 3, 4, 9, 255] {
                let mut damaged = answer.clone();
                damaged[at] = value;
                read(&damaged);
            }
        }
    }
}
