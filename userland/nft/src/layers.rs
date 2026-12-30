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
/// range, says nothing for sure: a field still needs its own check, and only what is in none of
/// the values contradicts it.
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
    /// Every transport protocol that the rule has checked for.
    pub named: Vec<u32>,
    /// What the network and the transport protocol may be, while they are open. Nothing if they
    /// may be anything.
    may_net: Vec<Option<&'static Header>>,
    may_transport: Vec<u32>,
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
        Self {
            link,
            ether: None,
            tagged: None,
            net,
            transport: Transport::Unknown,
            open,
            named: Vec::new(),
            may_net: Vec::new(),
            may_transport: Vec::new(),
            no_ether: false,
            icmp: None,
        }
    }

    /// The network protocol of the rule if it contradicts this one.
    pub fn other_net(&self, wanted: &Header) -> Option<&'static Header> {
        let may_be = self.may_net.is_empty() || self.may_net.iter().flatten().any(|n| *n == wanted);
        self.net.filter(|n| if self.open.net { !may_be } else { *n != wanted })
    }
    /// The transport protocol of the rule if it contradicts this one.
    pub fn other_transport(&self, wanted: u32) -> Option<u32> {
        let may_be = self.may_transport.is_empty() || self.may_transport.contains(&wanted);
        match self.transport {
            Transport::Is(n) if self.open.transport => (!may_be).then(|| self.may_transport.first().copied().unwrap_or(n)),
            Transport::Is(n) => (n != wanted).then_some(n),
            Transport::Unknown => None,
        }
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
        if self.sure_ether().is_some_and(is_vlan) && behind {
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
        // A range has more values than are listed. What a set with a name has is not known, and
        // it is taken for none that has a name.
        let is_free = !are_all && last != u32::MAX;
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
        let has_type = |known: &Option<u32>| known.is_some_and(|n| is_free || values.contains(&n));
        match (&left.node, field) {
            (_, ("ip", "protocol") | ("ip6", "nexthdr")) => {
                // A number without a header here may be an extension, and any protocol follows it.
                let known: Vec<u32> = values.iter().copied().filter(|v| Header::transport(*v).is_some()).collect();
                let is_known = known.len() == values.len();
                self.name_transport(&known, sure && is_known, is_free || !is_known);
            }
            (Node::Meta(key), _) if key.number == L4PROTO => self.name_transport(values, sure, is_free),
            (_, ("ether", "type")) => {
                note(&mut self.ether, &mut self.open.ether, Some(last), sure, has_type);
                // Behind a tag there is another type.
                let has_tag = values.iter().any(|v| is_vlan(*v));
                if !(sure && has_tag) && is_open {
                    self.name_net(values, sure, is_free || has_tag, Header::network);
                }
            }
            (_, ("vlan", "type")) => {
                note(&mut self.tagged, &mut self.open.tagged, Some(last), sure, has_type);
                if is_open {
                    self.name_net(values, sure, is_free, |n| Header::network(n).filter(|h| *h != &VLAN));
                }
            }
            (_, ("icmp" | "icmpv6", "type")) => {
                let list = values.iter().map(|v| *v as u8).collect();
                self.icmp = Some(Types { list, is_open: !are_all, is_check: false });
            }
            (Node::Meta(key), _) => match key.number {
                NFPROTO => self.name_net(values, sure, is_free, of_family),
                PROTOCOL if matches!(family, 5 | 7) => {
                    self.name_net(values, sure, is_free, |n| Some(Header::network(n).unwrap_or(Header::UNKNOWN)));
                }
                IIFTYPE => {
                    let may_be = is_free || values.contains(&1);
                    note(&mut self.link, &mut self.open.link, may_be || family == 7, sure, |link| *link && may_be);
                    self.no_ether = !may_be;
                }
                _ => {}
            },
            (_, ("ct", "l3proto")) => {
                self.name_net(values, sure, is_free, |n| of_family(n).filter(|h| *h != Header::UNKNOWN));
            }
            _ => {}
        }
    }
    /// A match names network protocols, by numbers that this function knows.
    fn name_net(&mut self, values: &[u32], sure: bool, is_free: bool, of: impl Fn(u32) -> Option<&'static Header>) {
        let all: Vec<_> = values.iter().map(|v| of(*v)).collect();
        // One that has a header here is told before one that has none.
        let first = all.iter().flatten().find(|n| **n != Header::UNKNOWN).copied();
        let last = all.last().copied().flatten();
        let named = if sure { last } else { first.or(last) };
        let allows = |net: &Option<&'static Header>| net.is_some() && (is_free || all.contains(net));
        note(&mut self.net, &mut self.open.net, named, sure, allows);
        if self.open.net {
            self.may_net = if is_free { Vec::new() } else { all };
        }
    }
    fn name_transport(&mut self, values: &[u32], sure: bool, is_free: bool) {
        let Some(last) = values.last() else { return };
        let allows = |t: &Transport| matches!(t, Transport::Is(n) if is_free || values.contains(n));
        note(&mut self.transport, &mut self.open.transport, Transport::Is(*last), sure, allows);
        if sure && !self.named.contains(last) {
            self.named.push(*last);
        }
        if self.open.transport {
            self.may_transport = if is_free { Vec::new() } else { values.to_vec() };
        }
    }
}

/// Remember a value. What the rule was sure of stays so when a match also allows it.
fn note<T: PartialEq>(known: &mut T, open: &mut bool, value: T, sure: bool, allows: impl Fn(&T) -> bool) {
    if !sure && !*open && allows(known) {
        return;
    }
    *known = value;
    *open = !sure;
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
