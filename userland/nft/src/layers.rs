//! What the matches of a rule have said about the headers of its packets. A field means what its
//! name says only behind these checks, when a rule is made and when one is read back.
use crate::ast::*;
use crate::proto::{self, Header, ARP, GRE, IP, IP6, VLAN};

pub const NFPROTO: u32 = 15;
pub const L4PROTO: u32 = 16;
pub const PROTOCOL: u32 = 1;
pub const IIFTYPE: u32 = 8;

/// The transport protocol, as far as the rule has checked it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transport {
    Unknown,
    Is(u32),
}

/// What a comparison only allows, beside other things. A set of several values, or one with a
/// range, says nothing for sure: its last value counts where two matches contradict each other,
/// but a field still needs its own check.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Open {
    pub link: bool,
    pub ether: bool,
    pub tagged: bool,
    pub net: bool,
    pub transport: bool,
}

/// The types of ICMP that a match leaves.
#[derive(Clone, Debug, PartialEq)]
pub struct Types {
    /// In the order in which they were given.
    pub list: Vec<u8>,
    /// There are others, which are not listed.
    pub is_open: bool,
    /// They come from the check of a field, and not from a match of the rule.
    pub is_check: bool,
}

impl Types {
    /// Whether every message that is left has one of these types.
    pub fn are_all(&self, of: &[u8]) -> bool {
        !self.is_open && self.list.iter().all(|t| of.contains(t))
    }
}

/// The check that a field needs, by what it reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Check {
    /// The family of the hook.
    Family,
    /// What the kernel says of the protocol of the packet.
    Protocol,
    /// The type in the header of Ethernet.
    Ether,
    /// The type behind the tag of a VLAN.
    Tagged,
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
    pub transport: Transport,
    pub open: Open,
    /// Every transport protocol that the rule has named.
    pub named: Vec<u32>,
    /// The rule asks for a device that is no Ethernet.
    pub no_ether: bool,
    pub icmp: Option<Types>,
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
        let open = Open::default();
        Self { link, ether: None, tagged: None, net, transport: Transport::Unknown, open, named: Vec::new(), no_ether: false, icmp: None }
    }

    /// The network protocol, the transport protocol, and the type of Ethernet, where the rule has
    /// checked that it is this one and no other.
    pub fn sure_net(&self) -> Option<&'static Header> {
        self.net.filter(|_| !self.open.net)
    }
    pub fn sure_transport(&self) -> Option<u32> {
        match self.transport {
            Transport::Is(n) if !self.open.transport => Some(n),
            _ => None,
        }
    }
    pub fn sure_ether(&self) -> Option<u32> {
        self.ether.filter(|_| !self.open.ether)
    }
    pub fn sure_link(&self) -> bool {
        self.link && !self.open.link
    }

    /// The check that a field of a network protocol needs here. Some of them look at the packet
    /// itself where they can.
    pub fn check_of(&self, family: u8, header: &Header, by_type: bool, tunnel: Option<&'static Header>) -> Check {
        let by_type = by_type || family == 7 && header == &ARP;
        let open = self.open;
        let behind = self.tagged.is_none_or(|t| Header::network(t).is_none()) || open.tagged || open.net;
        if self.ether.is_some_and(is_vlan) && behind {
            Check::Tagged
        } else if tunnel.is_some() || family == 7 || family == 5 && !self.sure_link() {
            if by_type && (family == 7 || tunnel.is_some_and(|t| t != &GRE)) { Check::Ether } else { Check::Protocol }
        } else if self.sure_link() {
            Check::Ether
        } else {
            Check::Family
        }
    }

    /// Remember what a match says about the headers: that a field has one of these values, or
    /// another one if they are not all.
    pub fn learn(&mut self, family: u8, left: &Expr, values: &[u32], are_all: bool) {
        let Some(last) = values.last().copied() else { return };
        let sure = are_all && values.iter().all(|v| *v == last);
        let is_open = !matches!(family, 2 | 10);
        let field = match &left.node {
            Node::Payload(Payload { header: Some((header, field)), .. }) => (header.name, header.fields[*field].name),
            Node::Meta(key) => ("meta", key.word),
            Node::Ct(key, _) => ("ct", key.word),
            _ => return,
        };
        let of_family = |n: u32| match n {
            2 => Some(&IP),
            10 => Some(&IP6),
            _ => Some(Header::UNKNOWN),
        };
        let open = &mut self.open;
        match (&left.node, field) {
            (_, ("ip", "protocol") | ("ip6", "nexthdr")) => self.name_transport(values, sure),
            (Node::Meta(key), _) if key.number == L4PROTO => self.name_transport(values, sure),
            (_, ("ether", "type")) => {
                note(&mut self.ether, &mut open.ether, Some(last), sure);
                if !is_vlan(last) && is_open {
                    note(&mut self.net, &mut open.net, Header::network(last), sure);
                }
            }
            (_, ("vlan", "type")) => {
                note(&mut self.tagged, &mut open.tagged, Some(last), sure);
                if is_open {
                    note(&mut self.net, &mut open.net, Header::network(last).filter(|h| *h != &VLAN), sure);
                }
            }
            (_, ("icmp" | "icmpv6", "type")) => {
                let list = values.iter().map(|v| *v as u8).collect();
                self.icmp = Some(Types { list, is_open: !are_all, is_check: false });
            }
            (Node::Meta(key), _) => match key.number {
                NFPROTO => note(&mut self.net, &mut open.net, of_family(last), sure),
                PROTOCOL if matches!(family, 5 | 7) => {
                    note(&mut self.net, &mut open.net, Some(Header::network(last).unwrap_or(Header::UNKNOWN)), sure);
                }
                IIFTYPE => {
                    note(&mut self.link, &mut open.link, last == 1 || family == 7, sure);
                    self.no_ether = last != 1;
                }
                _ => {}
            },
            (_, ("ct", "l3proto")) => {
                note(&mut self.net, &mut open.net, of_family(last).filter(|h| *h != Header::UNKNOWN), sure);
            }
            _ => {}
        }
    }
    fn name_transport(&mut self, values: &[u32], sure: bool) {
        let Some(last) = values.last() else { return };
        note(&mut self.transport, &mut self.open.transport, Transport::Is(*last), sure);
        for value in values {
            if !self.named.contains(value) {
                self.named.push(*value);
            }
        }
    }
}

/// Remember a value. What the rule was sure of stays so when a match only allows the same.
fn note<T: PartialEq>(known: &mut T, open: &mut bool, value: T, sure: bool) {
    let stays = *known == value && !*open;
    *known = value;
    *open = !sure && !stays;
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
        proto::LINK if layers.sure_ether().is_some_and(is_vlan) && at >= 112 => Some((&VLAN, 112)),
        proto::LINK if layers.sure_link() => Some((&proto::ETHER, 0)),
        proto::NETWORK => Some((layers.sure_net().filter(|h| *h != &VLAN)?, 0)),
        proto::TRANSPORT => match layers.sure_transport() {
            Some(n) => Some((Header::transport(n).unwrap_or(&proto::TH), 0)),
            _ => Some((&proto::TH, 0)),
        },
        _ => None,
    }
}
