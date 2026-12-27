//! geo: a value for the network that an address is in.
use crate::{access, client, conf::Rule, serve::Exchange, value::Value};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr},
};

pub struct Geo {
    /// What has the address. Without it that is the client.
    pub of: Option<Value>,
    pub table: Table,
    /// The servers whose X-Forwarded-For counts, and whether those in there do too.
    pub proxies: Vec<Rule>,
    pub is_recursive: bool,
}
pub enum Table {
    Networks(Networks),
    Ranges(Ranges),
}
/// The networks by the size of their prefix, the longest first.
#[derive(Default)]
pub struct Networks(Vec<(u8, HashMap<IpAddr, Vec<u8>>)>);
/// Ranges of IPv4 in their order, and the value of all other addresses. None has a part in
/// another.
#[derive(Default)]
pub struct Ranges {
    pub list: Vec<Range>,
    pub default: Option<Vec<u8>>,
}
type Range = (u32, u32, Vec<u8>);
/// What became of a new range.
#[derive(Debug, PartialEq)]
pub enum Added {
    New,
    /// It was there, with this value.
    Again(Vec<u8>),
    /// A part of it was in this one.
    Overlaps(u32, u32),
}

impl Networks {
    /// Put a network in, and take out the value that it had.
    pub fn put(&mut self, (net, bits): (IpAddr, u8), value: Vec<u8>) -> Option<Vec<u8>> {
        let place = self.0.partition_point(|(known, _)| *known > bits);
        if self.0.get(place).is_none_or(|(known, _)| *known != bits) {
            self.0.insert(place, (bits, HashMap::new()));
        }
        self.0[place].1.insert(net, value)
    }
    pub fn remove(&mut self, (net, bits): (IpAddr, u8)) -> bool {
        let mut maps = self.0.iter_mut();
        let own = maps.find(|(known, _)| *known == bits);
        own.is_some_and(|(_, nets)| nets.remove(&net).is_some())
    }
    fn find(&self, address: IpAddr) -> Option<&[u8]> {
        let most = if address.is_ipv4() { 32 } else { 128 };
        let own = self.0.iter().filter(|(bits, _)| *bits <= most);
        let mut found = own.map(|(bits, nets)| nets.get(&access::network(address, *bits)));
        found.find_map(|value| value).map(|value| &value[..])
    }
}
impl Ranges {
    /// The first range that does not end ahead of this address.
    fn place(&self, address: u32) -> usize {
        self.list.partition_point(|(_, end, _)| *end < address)
    }
    /// Put a range in. One within another takes its place there.
    pub fn put(&mut self, start: u32, end: u32, value: Vec<u8>) -> Added {
        let place = self.place(start);
        let old = match self.list.get_mut(place) {
            Some(old) if old.0 <= end => old,
            _ => {
                self.list.insert(place, (start, end, value));
                return Added::New;
            }
        };
        if (old.0, old.1) == (start, end) {
            return Added::Again(std::mem::replace(&mut old.2, value));
        }
        if start < old.0 || end > old.1 {
            return Added::Overlaps(old.0, old.1);
        }
        let old = old.clone();
        let ahead = (start > old.0).then(|| (old.0, start - 1, old.2.clone()));
        let behind = (end < old.1).then(|| (end + 1, old.1, old.2));
        let new = ahead.into_iter().chain([(start, end, value)]).chain(behind);
        self.list.splice(place..=place, new);
        Added::New
    }
    pub fn remove(&mut self, start: u32, end: u32) -> bool {
        let place = self.place(start);
        let own = self.list.get(place);
        let is_there = own.is_some_and(|own| (own.0, own.1) == (start, end));
        if is_there {
            self.list.remove(place);
        }
        is_there
    }
    fn find(&self, address: IpAddr) -> Option<&[u8]> {
        let own = match address {
            IpAddr::V4(address) => {
                let address = u32::from(address);
                let own = self.list.get(self.place(address));
                own.filter(|own| own.0 <= address).map(|own| &own.2)
            }
            IpAddr::V6(_) => None,
        };
        own.or(self.default.as_ref()).map(|value| &value[..])
    }
}

impl Exchange {
    pub fn place_of(&mut self, geo: &Geo) -> Vec<u8> {
        let address = match &geo.of {
            None => self.address(),
            Some(of) => {
                let text = self.expand(of);
                let text = std::str::from_utf8(&text).ok();
                text.and_then(|text| text.parse().ok())
            }
        };
        let is_proxy = |own: &IpAddr| access::verdict(&geo.proxies, Some(*own)).is_some();
        let told = address.filter(is_proxy).and_then(|_| {
            let lines = self.lines(b"x-forwarded-for");
            client::behind(lines.into_iter(), &geo.proxies, geo.is_recursive)
        });
        // What is no address counts as the last one of all.
        let address = told.map(|told| told.0).or(address);
        let address = address.map_or(Ipv4Addr::BROADCAST.into(), |own| own.to_canonical());
        let found = match &geo.table {
            Table::Networks(networks) => networks.find(address),
            Table::Ranges(ranges) => ranges.find(address),
        };
        found.unwrap_or_default().into()
    }
}

#[test]
fn ranges_in_ranges() {
    let mut ranges = Ranges::default();
    let mut put = |start, end, value: &str| ranges.put(start, end, value.into());
    assert_eq!(put(10, 20, "a"), Added::New);
    assert_eq!(put(30, 40, "b"), Added::New);
    assert_eq!(put(20, 25, "c"), Added::Overlaps(10, 20));
    assert_eq!(put(25, 45, "c"), Added::Overlaps(30, 40));
    assert_eq!(put(12, 14, "c"), Added::New);
    assert_eq!(put(10, 11, "d"), Added::Again(b"a".to_vec()));
    assert_eq!(put(36, 40, "e"), Added::New);
    assert!(ranges.remove(15, 20) && !ranges.remove(30, 40));
    ranges.default = Some(b"-".to_vec());
    let of = |number: u32| ranges.find(Ipv4Addr::from(number).into()).unwrap()[0] as char;
    let all: String = (9..=41).map(of).collect();
    assert_eq!(all, "-ddccc---------------bbbbbbeeeee-");
}
#[test]
fn the_smallest_network() {
    let mut networks = Networks::default();
    let net = |text: &str, bits| (text.parse::<IpAddr>().unwrap(), bits);
    for (net, value) in [
        (net("0.0.0.0", 0), "all"),
        (net("10.1.0.0", 16), "b"),
        (net("10.0.0.0", 8), "a"),
        (net("::", 0), "six"),
        (net("2001:db8::", 40), "doc"),
    ] {
        assert_eq!(networks.put(net, value.into()), None);
    }
    let of = |text: &str| networks.find(text.parse().unwrap()).map(<[u8]>::to_vec);
    for (address, value) in [
        ("10.1.2.3", "b"),
        ("10.2.2.3", "a"),
        ("11.2.2.3", "all"),
        ("2001:db8::1", "doc"),
        ("::a01:203", "six"),
    ] {
        assert_eq!(of(address), Some(value.into()), "{address}");
    }
    assert!(networks.remove(net("10.1.0.0", 16)) && !networks.remove(net("10.0.0.0", 9)));
    assert_eq!(networks.find("10.1.2.3".parse().unwrap()), Some(&b"a"[..]));
}
