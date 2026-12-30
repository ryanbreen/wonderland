//! What the matches of a rule have said about the headers of its packets. A field means what its
//! name says only behind these checks, when a rule is made and when one is read back.
//!
//! A match says something only if it asks for one value of a field as the packet has it, or for one
//! of a list of values that stands in the rule. Everything else says nothing: a set with a name, a
//! range, a field whose bits are changed first, and every comparison that is no equality.
use crate::ast::*;
use crate::proto::{self, Header, ARP, GRE, IP, IP6, VLAN};

pub const NFPROTO: u32 = 15;
pub const L4PROTO: u32 = 16;
pub const PROTOCOL: u32 = 1;
pub const IIFTYPE: u32 = 8;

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

/// The headers that the rule has checked for: the values that are left for each of them. None are
/// listed where nothing is known.
#[derive(Clone, Debug)]
pub struct Layers {
    /// Every packet of the family is a frame of Ethernet.
    is_frame: bool,
    /// The type of the device that the packet came from.
    device: Vec<u32>,
    /// The type of Ethernet, and the one behind the tag of a VLAN.
    ether: Vec<u32>,
    tagged: Vec<u32>,
    net: Vec<&'static Header>,
    transport: Vec<u32>,
    pub icmp: Vec<u32>,
    /// A match has asked for the transport protocol, whatever it said about it.
    pub asks_transport: bool,
}

pub fn is_vlan(ether: u32) -> bool {
    matches!(ether, 0x8100 | 0x88a8)
}

/// The one value that is left.
fn one<T: Copy>(known: &[T]) -> Option<T> {
    if let [one] = known { Some(*one) } else { None }
}
/// Only these values are left. What two matches say must hold together. Where it cannot, no packet
/// gets further, and one value counts for more than a list.
fn note<T: Copy + PartialEq>(known: &mut Vec<T>, values: &[T]) {
    if known.iter().any(|k| values.contains(k)) {
        known.retain(|k| values.contains(k));
    } else if known.is_empty() || values.len() == 1 {
        known.clear();
        for value in values {
            if !known.contains(value) {
                known.push(*value);
            }
        }
    }
}

impl Layers {
    pub fn new(family: u8) -> Self {
        let net: &[&'static Header] = match family {
            2 => &[&IP],
            10 => &[&IP6],
            3 => &[&ARP],
            _ => &[],
        };
        Self {
            is_frame: family == 7,
            device: Vec::new(),
            ether: Vec::new(),
            tagged: Vec::new(),
            net: net.to_vec(),
            transport: Vec::new(),
            icmp: Vec::new(),
            asks_transport: false,
        }
    }
    /// Something was written to this layer of the packet, so what its header said, and what the
    /// headers behind it said, no longer holds.
    pub fn forget(&mut self, base: u32, family: u8) {
        if base == proto::LINK {
            *self = Self { asks_transport: self.asks_transport, ..Self::new(family) };
        }
        if base == proto::NETWORK {
            self.transport.clear();
        }
        self.icmp.clear();
    }

    /// The network protocol of the rule if it contradicts this one.
    pub fn other_net(&self, wanted: &Header) -> Option<&'static Header> {
        if self.net.iter().any(|n| *n == wanted) {
            return None;
        }
        // One that has a header here is told before one that has none.
        self.net.iter().copied().find(|n| *n != Header::UNKNOWN).or(self.net.first().copied())
    }
    /// The transport protocol of the rule if it contradicts this one.
    pub fn other_transport(&self, wanted: u32) -> Option<u32> {
        self.transport.first().copied().filter(|_| !self.transport.contains(&wanted))
    }

    /// The network protocol and the transport protocol, where only one is left.
    pub fn sure_net(&self) -> Option<&'static Header> {
        one(&self.net)
    }
    pub fn sure_transport(&self) -> Option<u32> {
        one(&self.transport)
    }
    pub fn has_several_transports(&self) -> bool {
        self.transport.len() > 1
    }
    pub fn has_link(&self) -> bool {
        self.is_frame || self.device == [1]
    }
    /// The rule asks for a device that is no Ethernet.
    pub fn no_link(&self) -> bool {
        !self.is_frame && !self.device.is_empty() && !self.device.contains(&1)
    }
    pub fn has_tag(&self) -> bool {
        !self.ether.is_empty() && self.ether.iter().all(|e| is_vlan(*e))
    }

    /// The check that a field of a network protocol needs here. Some of them look at the packet
    /// itself where they can.
    pub fn check_of(&self, family: u8, header: &Header, by_type: bool, tunnel: Option<&'static Header>) -> Check {
        let by_type = by_type || family == 7 && header == &ARP;
        // What stands behind the tag was not said, or it is no network protocol that is known.
        let is_behind = one(&self.tagged).is_none_or(|t| Header::network(t).is_none()) || self.net.len() > 1;
        if self.has_tag() && is_behind {
            Check::Tagged
        } else if tunnel.is_some() || family == 7 || family == 5 && !self.has_link() {
            if by_type && (family == 7 || tunnel.is_some_and(|t| t != &GRE)) { Check::Ether } else { Check::Protocol }
        } else if self.has_link() {
            Check::Ether
        } else {
            Check::Family
        }
    }
    /// The rule has this check of the network protocol now.
    pub fn is_checked(&mut self, family: u8, header: &'static Header, check: Check) {
        match check {
            Check::Tagged => note(&mut self.tagged, &[header.key]),
            Check::Ether if family != 7 => note(&mut self.ether, &[header.key]),
            _ => {}
        }
        self.net = vec![header];
    }

    pub fn is_ethernet(&mut self) {
        self.device = vec![1];
    }
    pub fn is_tagged(&mut self) {
        self.ether = vec![VLAN.key];
    }
    pub fn is_transport(&mut self, key: u32) {
        self.transport = vec![key];
        self.asks_transport = true;
    }
    /// A match looks at this field.
    pub fn asks(&mut self, left: &Expr) {
        self.asks_transport |= match &left.node {
            Node::Payload(Payload { header: Some((header, field)), .. }) => {
                matches!((header.name, header.fields[*field].name), ("ip", "protocol") | ("ip6", "nexthdr"))
            }
            Node::Meta(key) => key.number == L4PROTO,
            _ => false,
        };
    }

    /// Remember that a field has one of these values.
    pub fn learn(&mut self, family: u8, left: &Expr, values: &[u32]) {
        let field = match &left.node {
            Node::Payload(Payload { header: Some((header, field)), .. }) => (header.name, header.fields[*field].name),
            Node::Meta(key) => ("meta", key.word),
            Node::Ct(key, _) => ("ct", key.word),
            _ => return,
        };
        let has_no_net = !matches!(family, 2 | 10);
        let of_family = |n: u32| match n {
            2 => Some(&IP),
            10 => Some(&IP6),
            _ => Some(Header::UNKNOWN),
        };
        match (&left.node, field) {
            (_, ("ip", "protocol") | ("ip6", "nexthdr")) => {
                // A number without a header here may be an extension, and any protocol follows it.
                if values.iter().all(|v| Header::transport(*v).is_some()) {
                    note(&mut self.transport, values);
                }
            }
            (Node::Meta(key), _) if key.number == L4PROTO => note(&mut self.transport, values),
            (_, ("ether", "type")) => {
                note(&mut self.ether, values);
                // Behind a tag there is another type.
                if has_no_net && !values.iter().any(|v| is_vlan(*v)) {
                    self.name_net(values, Header::network);
                }
            }
            (_, ("vlan", "type")) => {
                note(&mut self.tagged, values);
                if has_no_net {
                    self.name_net(values, |n| Header::network(n).filter(|h| *h != &VLAN));
                }
            }
            (_, ("icmp" | "icmpv6", "type")) => note(&mut self.icmp, values),
            (Node::Meta(key), _) => match key.number {
                NFPROTO => self.name_net(values, of_family),
                PROTOCOL if matches!(family, 5 | 7) => {
                    self.name_net(values, |n| Some(Header::network(n).unwrap_or(Header::UNKNOWN)));
                }
                IIFTYPE => note(&mut self.device, values),
                _ => {}
            },
            (_, ("ct", "l3proto")) => {
                self.name_net(values, |n| of_family(n).filter(|h| *h != Header::UNKNOWN));
            }
            _ => {}
        }
    }
    /// A match names network protocols. One without a header here says nothing.
    fn name_net(&mut self, values: &[u32], of: impl Fn(u32) -> Option<&'static Header>) {
        if let Some(all) = values.iter().map(|v| of(*v)).collect::<Option<Vec<_>>>() {
            note(&mut self.net, &all);
        }
    }
    /// The same packet with what is known of its Ethernet header elsewhere.
    pub fn with_link(&self, other: &Self, but: Check) -> Self {
        let mut out = Self { device: other.device.clone(), ..self.clone() };
        if but != Check::Ether {
            out.ether.clone_from(&other.ether);
        }
        if but != Check::Tagged {
            out.tagged.clone_from(&other.tagged);
        }
        out
    }
    /// The same, before the checks that a later field of that header brings.
    pub fn without_link(&mut self, device: bool, tag: bool) {
        if device {
            self.device.clear();
        }
        if tag {
            self.ether.clear();
        }
    }
}

/// The layer of the packet whose header says something else once this is written. A mark is in
/// none, and a field that never says what a header is, such as a port, changes nothing.
pub fn written(to: &Expr) -> Option<u32> {
    match &to.node {
        Node::Payload(p) => match p.header {
            Some((header, field)) if !matches!(header.fields[field].name, "type" | "protocol" | "nexthdr") => None,
            _ => Some(p.base),
        },
        Node::Exthdr(x) if x.group == proto::IPV6 => Some(proto::NETWORK),
        _ => None,
    }
}

/// Whether every message that is left has one of these types.
pub fn are_all(known: &[u32], types: &[u8]) -> bool {
    !known.is_empty() && known.iter().all(|t| types.iter().any(|n| u32::from(*n) == *t))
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
        proto::LINK if layers.has_tag() && at >= 112 => Some((&VLAN, 112)),
        proto::LINK if layers.has_link() => Some((&proto::ETHER, 0)),
        proto::NETWORK => Some((layers.sure_net().filter(|h| *h != &VLAN)?, 0)),
        proto::TRANSPORT => match layers.sure_transport() {
            Some(n) => Some((Header::transport(n).unwrap_or(&proto::TH), 0)),
            _ => Some((&proto::TH, 0)),
        },
        _ => None,
    }
}
