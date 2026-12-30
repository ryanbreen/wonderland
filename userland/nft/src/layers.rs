//! What the matches of a rule have said about the headers of its packets. A field means what its
//! name says only behind these checks, when a rule is made and when one is read back.
use crate::ast::*;
use crate::proto::{self, Header, ARP, IP, IP6, VLAN};

pub const NFPROTO: u32 = 15;
pub const L4PROTO: u32 = 16;
pub const PROTOCOL: u32 = 1;
pub const IIFTYPE: u32 = 8;

/// The transport protocol, as far as the rule has checked it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transport {
    Unknown,
    Is(u32),
    /// One of several.
    Several,
}

/// The headers that the rule has checked for.
#[derive(Clone, Debug)]
pub struct Layers {
    /// The packet has an Ethernet header.
    pub link: bool,
    /// The type of Ethernet, and the one behind the tag of a VLAN.
    pub ether: Option<u32>,
    pub tagged: Option<u32>,
    pub net: Option<&'static Header>,
    /// A set named more than one of them.
    pub is_mixed: bool,
    pub transport: Transport,
    /// Every transport protocol that the rule has named.
    pub named: Vec<u32>,
    /// The rule asks for a device that is no Ethernet.
    pub no_ether: bool,
    /// The types of ICMP that a match leaves.
    pub icmp: Option<Vec<u8>>,
}

pub fn is_vlan(ether: u32) -> bool {
    matches!(ether, 0x8100 | 0x88a8)
}

impl Layers {
    pub fn new(family: u8) -> Self {
        let net: Option<&'static Header> = match family {
            2 => Some(&IP),
            10 => Some(&IP6),
            3 => Some(&ARP),
            _ => None,
        };
        let link = family == 7;
        Self { link, ether: None, tagged: None, net, is_mixed: false, transport: Transport::Unknown, named: Vec::new(), no_ether: false, icmp: None }
    }

    /// Remember what a comparison with one value says about the headers.
    pub fn learn(&mut self, family: u8, left: &Expr, value: u32) {
        let of_family = |n: u32| match n {
            2 => Some(&IP),
            10 => Some(&IP6),
            _ => Some(Header::UNKNOWN),
        };
        let is_open = !matches!(family, 2 | 10);
        match &left.node {
            Node::Payload(Payload { header: Some((header, field)), .. }) => {
                match (header.name, header.fields[*field].name) {
                    ("ip", "protocol") | ("ip6", "nexthdr") => self.transport = Transport::Is(value),
                    ("ether", "type") => {
                        self.ether = Some(value);
                        if !is_vlan(value) && is_open {
                            self.net = Header::network(value);
                        }
                    }
                    ("vlan", "type") => {
                        self.tagged = Some(value);
                        if is_open {
                            self.net = Header::network(value).filter(|h| *h != &VLAN);
                        }
                    }
                    ("icmp" | "icmpv6", "type") => self.icmp = Some(vec![value as u8]),
                    _ => {}
                }
            }
            Node::Meta(key) => match key.number {
                L4PROTO => self.transport = Transport::Is(value),
                NFPROTO => self.net = of_family(value),
                PROTOCOL if matches!(family, 5 | 7) => {
                    self.net = Some(Header::network(value).unwrap_or(Header::UNKNOWN));
                }
                IIFTYPE => (self.link, self.no_ether) = (value == 1 || family == 7, value != 1),
                _ => {}
            },
            Node::Ct(key, _) if key.word == "l3proto" => self.net = of_family(value).filter(|h| *h != Header::UNKNOWN),
            _ => {}
        }
    }
    /// The same for a comparison with several values, which are not all known.
    pub fn learn_several(&mut self, left: &Expr, values: Vec<u8>) {
        match &left.node {
            Node::Payload(Payload { header: Some((header, field)), .. }) => {
                match (header.name, header.fields[*field].name) {
                    ("ip", "protocol") | ("ip6", "nexthdr") => self.transport = Transport::Several,
                    ("icmp" | "icmpv6", "type") => self.icmp = Some(values),
                    _ => {}
                }
            }
            Node::Meta(key) if key.number == L4PROTO => self.transport = Transport::Several,
            Node::Meta(key) if key.number == IIFTYPE => self.no_ether = values.iter().any(|v| *v != 1),
            Node::Concat(parts) => {
                parts.iter().for_each(|p| self.learn_several(p, Vec::new()));
                // The name of a field says which protocol it is of, beside the protocol itself.
                let is_open = self.transport == Transport::Several;
                let named = parts.iter().find_map(|p| match &p.node {
                    Node::Payload(Payload { header: Some((h, _)), tunnel: None, .. }) if h.base == proto::TRANSPORT && h.key != 0 => Some(h.key),
                    _ => None,
                });
                if let (Some(key), true) = (named, is_open) {
                    self.transport = Transport::Is(key);
                }
            }
            _ => {}
        }
    }
}

/// The types of messages that have a field, where not all have it.
pub fn icmp_types(header: &Header, field: usize) -> &'static [u8] {
    match (header.id, header.fields[field].name) {
        (4, "id" | "sequence") => &[8, 0],
        (4, "gateway") => &[5],
        (4, "mtu") => &[3],
        (14, "id" | "sequence") => &[128, 129],
        (14, "mtu") => &[2],
        (14, "parameter-problem") => &[4],
        (14, "max-delay") => &[130],
        (14, "taddr") => &[130, 131, 132, 135, 136, 137],
        (14, "daddr") => &[137],
        _ => &[],
    }
}

/// The header that a place in the packet belongs to, and how many bits come before it from the
/// start of its layer.
pub fn header_at(layers: &Layers, base: u32, at: u32) -> Option<(&'static Header, u32)> {
    match base {
        proto::LINK if layers.ether.is_some_and(is_vlan) && at >= 112 => Some((&VLAN, 112)),
        proto::LINK if layers.link => Some((&proto::ETHER, 0)),
        proto::NETWORK => Some((layers.net.filter(|h| *h != &VLAN)?, 0)),
        proto::TRANSPORT => match layers.transport {
            Transport::Is(n) => Some((Header::transport(n).unwrap_or(&proto::TH), 0)),
            _ => Some((&proto::TH, 0)),
        },
        _ => None,
    }
}
