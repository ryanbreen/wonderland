//! The headers of packets: where their fields are, and what type they have.
use crate::types::*;

pub const LINK: u32 = 0;
pub const NETWORK: u32 = 1;
pub const TRANSPORT: u32 = 2;
pub const INNER: u32 = 3;

#[derive(Debug)]
pub struct Field {
    pub name: &'static str,
    /// Bits from the start of the header.
    pub at: u32,
    pub bits: u32,
    pub ty: Ref,
}

#[derive(Debug)]
pub struct Header {
    pub name: &'static str,
    /// The number of the header in what a set remembers of `typeof`.
    pub id: u32,
    pub base: u32,
    /// The value of the field one header below that announces this one: a type of Ethernet, or a
    /// protocol of IP.
    pub key: u32,
    pub fields: &'static [Field],
}

impl PartialEq for Header {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

const fn f(name: &'static str, at: u32, bits: u32, ty: Ref) -> Field {
    Field { name, at, bits, ty }
}
/// A number, one after another.
const fn n(name: &'static str, at: u32, bits: u32) -> Field {
    f(name, at, bits, &INTEGER)
}

macro_rules! headers {
    ($($id:ident = $name:literal, $n:literal, $base:ident, $key:literal, [$($field:expr),* $(,)?];)*) => {
        $(pub static $id: Header = Header {
            name: $name, id: $n, base: $base, key: $key, fields: &[$($field),*],
        };)*
        pub static HEADERS: &[&Header] = &[$(&$id),*];
    };
}

headers! {
    AH = "ah", 1, TRANSPORT, 51, [f("nexthdr", 0, 8, &INET_PROTO), n("hdrlength", 8, 8), n("reserved", 16, 16),
        n("spi", 32, 32), n("sequence", 64, 32)];
    ESP = "esp", 2, TRANSPORT, 50, [n("spi", 0, 32), n("sequence", 32, 32)];
    COMP = "comp", 3, TRANSPORT, 108, [f("nexthdr", 0, 8, &INET_PROTO), f("flags", 8, 8, &BITMASK), n("cpi", 16, 16)];
    ICMP = "icmp", 4, TRANSPORT, 1, [f("type", 0, 8, &ICMP_TYPE), f("code", 8, 8, &ICMP_CODE), n("checksum", 16, 16),
        n("id", 32, 16), n("sequence", 48, 16), n("gateway", 32, 32), n("mtu", 48, 16)];
    IGMP = "igmp", 5, TRANSPORT, 2, [f("type", 0, 8, &IGMP_TYPE), n("checksum", 16, 16), n("mrt", 8, 8),
        n("group", 32, 32)];
    UDP = "udp", 6, TRANSPORT, 17, [f("sport", 0, 16, &INET_SERVICE), f("dport", 16, 16, &INET_SERVICE),
        n("length", 32, 16), n("checksum", 48, 16)];
    UDPLITE = "udplite", 7, TRANSPORT, 136, [f("sport", 0, 16, &INET_SERVICE), f("dport", 16, 16, &INET_SERVICE),
        n("csumcov", 32, 16), n("checksum", 48, 16)];
    TCP = "tcp", 8, TRANSPORT, 6, [f("sport", 0, 16, &INET_SERVICE), f("dport", 16, 16, &INET_SERVICE),
        n("sequence", 32, 32), n("ackseq", 64, 32), n("doff", 96, 4), n("reserved", 100, 4),
        f("flags", 104, 8, &TCP_FLAG), n("window", 112, 16), n("checksum", 128, 16), n("urgptr", 144, 16)];
    DCCP = "dccp", 9, TRANSPORT, 33, [f("sport", 0, 16, &INET_SERVICE), f("dport", 16, 16, &INET_SERVICE),
        f("type", 67, 4, &DCCP_PKTTYPE)];
    SCTP = "sctp", 10, TRANSPORT, 132, [f("sport", 0, 16, &INET_SERVICE), f("dport", 16, 16, &INET_SERVICE),
        n("vtag", 32, 32), n("checksum", 64, 32)];
    TH = "th", 11, TRANSPORT, 0, [f("sport", 0, 16, &INET_SERVICE), f("dport", 16, 16, &INET_SERVICE)];
    IP = "ip", 12, NETWORK, 0x0800, [n("version", 0, 4), n("hdrlength", 4, 4), f("dscp", 8, 6, &DSCP),
        f("ecn", 14, 2, &ECN), n("length", 16, 16), n("id", 32, 16), f("frag-off", 48, 16, &HEXADECIMAL),
        n("ttl", 64, 8), f("protocol", 72, 8, &INET_PROTO), n("checksum", 80, 16), f("saddr", 96, 32, &IPV4_ADDR),
        f("daddr", 128, 32, &IPV4_ADDR)];
    IP6 = "ip6", 13, NETWORK, 0x86dd, [n("version", 0, 4), f("dscp", 4, 6, &DSCP), f("ecn", 10, 2, &ECN),
        n("flowlabel", 12, 20), n("length", 32, 16), f("nexthdr", 48, 8, &INET_PROTO), n("hoplimit", 56, 8),
        f("saddr", 64, 128, &IPV6_ADDR), f("daddr", 192, 128, &IPV6_ADDR)];
    ICMPV6 = "icmpv6", 14, TRANSPORT, 58, [f("type", 0, 8, &ICMPV6_TYPE), f("code", 8, 8, &ICMPV6_CODE),
        n("checksum", 16, 16), n("parameter-problem", 32, 32), n("mtu", 32, 32), n("id", 32, 16),
        n("sequence", 48, 16), n("max-delay", 32, 16), f("taddr", 64, 128, &IPV6_ADDR),
        f("daddr", 192, 128, &IPV6_ADDR)];
    ARP = "arp", 15, NETWORK, 0x0806, [n("htype", 0, 16), f("ptype", 16, 16, &ETHER_TYPE), n("hlen", 32, 8),
        n("plen", 40, 8), f("operation", 48, 16, &ARP_OP), f("saddr ether", 64, 48, &ETHER_ADDR),
        f("saddr ip", 112, 32, &IPV4_ADDR), f("daddr ether", 144, 48, &ETHER_ADDR), f("daddr ip", 192, 32, &IPV4_ADDR)];
    VLAN = "vlan", 16, LINK, 0x8100, [n("pcp", 0, 3), n("dei", 3, 1), n("cfi", 3, 1), n("id", 4, 12),
        f("type", 16, 16, &ETHER_TYPE)];
    ETHER = "ether", 17, LINK, 1, [f("daddr", 0, 48, &ETHER_ADDR), f("saddr", 48, 48, &ETHER_ADDR),
        f("type", 96, 16, &ETHER_TYPE)];
    VXLAN = "vxlan", 18, INNER, 0, [n("vni", 32, 24), f("flags", 0, 8, &BITMASK)];
    GENEVE = "geneve", 19, INNER, 0, [n("vni", 32, 24), f("type", 16, 16, &ETHER_TYPE)];
    GRE = "gre", 20, TRANSPORT, 47, [n("version", 13, 3), n("flags", 0, 5), f("protocol", 16, 16, &ETHER_TYPE)];
    GRETAP = "gretap", 21, INNER, 0, [];
}

impl Header {
    pub fn named(name: &str) -> Option<&'static Self> {
        HEADERS.iter().copied().find(|h| h.name == name)
    }
    pub fn numbered(id: u32) -> Option<&'static Self> {
        HEADERS.iter().copied().find(|h| h.id == id)
    }
    pub fn field(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| f.name == name)
    }
    /// The header of a transport protocol by its number.
    pub fn transport(key: u32) -> Option<&'static Self> {
        HEADERS.iter().copied().find(|h| h.base == TRANSPORT && h.key == key && key != 0)
    }
    /// The header that a type of Ethernet announces.
    pub fn network(key: u32) -> Option<&'static Self> {
        if key == 0x88a8 {
            return Some(&VLAN);
        }
        [&IP, &IP6, &ARP, &VLAN].into_iter().find(|h| h.key == key)
    }
    /// A network layer that no name is known for.
    pub const UNKNOWN: &'static Self = &Self { name: "unknown", id: u32::MAX, base: NETWORK, key: 0, fields: &[] };
    pub fn is_tunnel(&self) -> bool {
        matches!(self.id, 18..=21)
    }
}

/// The groups of options and extension headers that a packet may have.
pub const IPV6: u32 = 0;
pub const TCP_OPTION: u32 = 1;
pub const IP_OPTION: u32 = 2;
pub const SCTP_CHUNK: u32 = 3;
pub const DCCP_OPTION: u32 = 4;

/// An extension header, an option, or a chunk.
#[derive(Debug)]
pub struct Extra {
    pub name: &'static str,
    pub group: u32,
    /// The number that the packet has for it.
    pub kind: u8,
    /// Its number in what a set remembers of `typeof`, for the headers of IPv6.
    pub id: u32,
    /// The place of the first field in that list.
    pub first: u32,
    pub fields: &'static [Field],
}

impl PartialEq for Extra {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.group == other.group
    }
}

/// The fields that every option of TCP begins with.
macro_rules! option {
    ($($field:expr),*) => { &[n("kind", 0, 8), n("length", 8, 8) $(, $field)*] };
}
macro_rules! ip_option {
    ($($field:expr),*) => { &[n("type", 0, 8), n("length", 8, 8) $(, $field)*] };
}
macro_rules! chunk {
    ($($field:expr),*) => { &[n("type", 0, 8), n("flags", 8, 8), n("length", 16, 16) $(, $field)*] };
}

macro_rules! extras {
    ($($group:ident $name:literal $kind:literal $id:literal $first:literal $fields:expr;)*) => {
        pub static EXTRAS: &[Extra] = &[$(Extra {
            name: $name, group: $group, kind: $kind, id: $id, first: $first, fields: $fields,
        }),*];
    };
}

const PLACE: &[Field] = ip_option![n("ptr", 16, 8), f("addr", 24, 32, &IPV4_ADDR)];
const INIT: &[Field] = chunk![
    n("init-tag", 32, 32),
    n("a-rwnd", 64, 32),
    n("num-outbound-streams", 96, 16),
    n("num-inbound-streams", 112, 16),
    n("initial-tsn", 128, 32)
];

extras! {
    IPV6 "hbh" 0 1 1 &[f("nexthdr", 0, 8, &INET_PROTO), n("hdrlength", 8, 8)];
    IPV6 "rt" 43 2 1 &[f("nexthdr", 0, 8, &INET_PROTO), n("hdrlength", 8, 8), n("type", 16, 8), n("seg-left", 24, 8)];
    IPV6 "srh" 43 5 1 &[n("last-entry", 32, 8), n("flags", 40, 8), n("tag", 48, 16),
        f("sid[1]", 64, 128, &IPV6_ADDR), f("sid[2]", 192, 128, &IPV6_ADDR), f("sid[3]", 320, 128, &IPV6_ADDR),
        f("sid[4]", 448, 128, &IPV6_ADDR), f("sid[5]", 576, 128, &IPV6_ADDR), f("sid[6]", 704, 128, &IPV6_ADDR),
        f("sid[7]", 832, 128, &IPV6_ADDR), f("sid[8]", 960, 128, &IPV6_ADDR)];
    IPV6 "rt0" 43 3 1 &[n("reserved", 32, 32), f("addr[1]", 64, 128, &IPV6_ADDR), f("addr[2]", 192, 128, &IPV6_ADDR),
        f("addr[3]", 320, 128, &IPV6_ADDR), f("addr[4]", 448, 128, &IPV6_ADDR), f("addr[5]", 576, 128, &IPV6_ADDR),
        f("addr[6]", 704, 128, &IPV6_ADDR), f("addr[7]", 832, 128, &IPV6_ADDR), f("addr[8]", 960, 128, &IPV6_ADDR)];
    IPV6 "rt2" 43 4 1 &[n("reserved", 32, 32), f("addr", 64, 128, &IPV6_ADDR)];
    IPV6 "frag" 44 6 1 &[f("nexthdr", 0, 8, &INET_PROTO), n("reserved", 8, 8), n("frag-off", 16, 13),
        n("reserved2", 29, 2), n("more-fragments", 31, 1), n("id", 32, 32)];
    IPV6 "dst" 60 7 1 &[f("nexthdr", 0, 8, &INET_PROTO), n("hdrlength", 8, 8)];
    IPV6 "mh" 135 8 1 &[f("nexthdr", 0, 8, &INET_PROTO), n("hdrlength", 8, 8), f("type", 16, 8, &MH_TYPE),
        n("reserved", 24, 8), n("checksum", 32, 16)];

    TCP_OPTION "eol" 0 0 0 &[n("kind", 0, 8)];
    TCP_OPTION "nop" 1 0 0 &[n("kind", 0, 8)];
    TCP_OPTION "maxseg" 2 0 0 option![n("size", 16, 16)];
    TCP_OPTION "window" 3 0 0 option![n("count", 16, 8)];
    TCP_OPTION "sack-perm" 4 0 0 option![];
    TCP_OPTION "sack" 5 0 0 option![n("left", 16, 32), n("right", 48, 32)];
    TCP_OPTION "timestamp" 8 0 0 option![n("tsval", 16, 32), n("tsecr", 48, 32)];
    TCP_OPTION "md5sig" 19 0 0 option![];
    TCP_OPTION "mptcp" 30 0 0 option![f("subtype", 16, 4, &MPTCP)];
    TCP_OPTION "fastopen" 34 0 0 option![];
    TCP_OPTION "sack0" 5 0 0 option![n("left", 16, 32), n("right", 48, 32)];
    TCP_OPTION "sack1" 5 0 2 &[n("left", 80, 32), n("right", 112, 32), n("kind", 0, 8), n("length", 8, 8)];
    TCP_OPTION "sack2" 5 0 4 &[n("left", 144, 32), n("right", 176, 32), n("kind", 0, 8), n("length", 8, 8)];
    TCP_OPTION "sack3" 5 0 6 &[n("left", 208, 32), n("right", 240, 32), n("kind", 0, 8), n("length", 8, 8)];

    IP_OPTION "lsrr" 131 0 1 PLACE;
    IP_OPTION "rr" 7 0 1 PLACE;
    IP_OPTION "ssrr" 137 0 1 PLACE;
    IP_OPTION "ra" 148 0 1 ip_option![n("value", 16, 16)];

    SCTP_CHUNK "data" 0 0 0 chunk![n("tsn", 32, 32), n("stream", 64, 16), n("ssn", 80, 16), n("ppid", 96, 32)];
    SCTP_CHUNK "init" 1 0 0 INIT;
    SCTP_CHUNK "init-ack" 2 0 0 INIT;
    SCTP_CHUNK "sack" 3 0 0 chunk![n("cum-tsn-ack", 32, 32), n("a-rwnd", 64, 32), n("num-gap-ack-blocks", 96, 16),
        n("num-dup-tsns", 112, 16)];
    SCTP_CHUNK "heartbeat" 4 0 0 chunk![];
    SCTP_CHUNK "heartbeat-ack" 5 0 0 chunk![];
    SCTP_CHUNK "abort" 6 0 0 chunk![];
    SCTP_CHUNK "shutdown" 7 0 0 chunk![n("cum-tsn-ack", 32, 32)];
    SCTP_CHUNK "shutdown-ack" 8 0 0 chunk![];
    SCTP_CHUNK "error" 9 0 0 chunk![];
    SCTP_CHUNK "cookie-echo" 10 0 0 chunk![];
    SCTP_CHUNK "cookie-ack" 11 0 0 chunk![];
    SCTP_CHUNK "ecne" 12 0 0 chunk![n("lowest-tsn", 32, 32)];
    SCTP_CHUNK "cwr" 13 0 0 chunk![n("lowest-tsn", 32, 32)];
    SCTP_CHUNK "shutdown-complete" 14 0 0 chunk![];
    SCTP_CHUNK "asconf-ack" 128 0 0 chunk![n("seqno", 32, 32)];
    SCTP_CHUNK "forward-tsn" 192 0 0 chunk![n("new-cum-tsn", 32, 32)];
    SCTP_CHUNK "asconf" 193 0 0 chunk![n("seqno", 32, 32)];
}

impl Extra {
    pub fn named(group: u32, name: &str) -> Option<&'static Self> {
        let name = if name == "mss" && group == TCP_OPTION { "maxseg" } else { name };
        EXTRAS.iter().find(|e| e.group == group && e.name == name)
    }
    pub fn field(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| f.name == name)
    }
}

/// What `meta` reads, and what `iif` and others read without that word.
pub struct Key {
    pub word: &'static str,
    pub number: u32,
    pub ty: Ref,
    pub bits: u32,
    /// The word stands alone in a listing.
    pub alone: bool,
}

const fn key(word: &'static str, number: u32, ty: Ref, bits: u32) -> Key {
    Key { word, number, ty, bits, alone: matches!(number, 4..=7 | 21 | 22) }
}

pub static META: &[Key] = &[
    key("length", 0, &HOST_INTEGER, 32),
    key("protocol", 1, &ETHER_TYPE, 16),
    key("priority", 2, &CLASSID, 32),
    key("mark", 3, &MARK, 32),
    key("iif", 4, &IFACE_INDEX, 32),
    key("oif", 5, &IFACE_INDEX, 32),
    key("iifname", 6, &IFNAME, 128),
    key("oifname", 7, &IFNAME, 128),
    key("iiftype", 8, &IFACE_TYPE, 16),
    key("oiftype", 9, &IFACE_TYPE, 16),
    key("skuid", 10, &UID, 32),
    key("skgid", 11, &GID, 32),
    key("nftrace", 12, &HOST_INTEGER, 1),
    key("rtclassid", 13, &REALM, 32),
    key("secmark", 14, &HOST_INTEGER, 32),
    key("nfproto", 15, &NF_PROTO, 8),
    key("l4proto", 16, &INET_PROTO, 8),
    key("ibrname", 17, &IFNAME, 128),
    key("obrname", 18, &IFNAME, 128),
    key("pkttype", 19, &PKT_TYPE, 8),
    key("cpu", 20, &HOST_INTEGER, 32),
    key("iifgroup", 21, &DEVGROUP, 32),
    key("oifgroup", 22, &DEVGROUP, 32),
    key("cgroup", 23, &HOST_INTEGER, 32),
    key("random", 24, &INTEGER, 32),
    key("ipsec", 25, &BOOLEAN, 8),
    key("iifkind", 26, &IFNAME, 128),
    key("oifkind", 27, &IFNAME, 128),
    key("ibrpvid", 28, &HOST_INTEGER, 16),
    key("ibrvproto", 29, &ETHER_TYPE, 16),
    key("time", 30, &DATE, 64),
    key("day", 31, &DAY, 8),
    key("hour", 32, &HOUR, 32),
    key("sdif", 33, &IFACE_INDEX, 32),
    key("sdifname", 34, &IFNAME, 128),
    key("broute", 35, &HOST_INTEGER, 1),
];

/// Other words for the same.
const META_ALSO: &[(&str, &str)] =
    &[("ibriport", "ibrname"), ("obriport", "obrname"), ("secpath", "ipsec")];

pub fn meta(word: &str) -> Option<&'static Key> {
    let word = META_ALSO.iter().find(|a| a.0 == word).map_or(word, |a| a.1);
    META.iter().find(|k| k.word == word)
}
/// The words that need no `meta` before them.
pub const UNQUALIFIED: &[&str] = &[
    "mark", "iif", "iifname", "iiftype", "oif", "oifname", "oiftype", "skuid", "skgid", "nftrace",
    "rtclassid", "ibriport", "obriport", "ibrname", "obrname", "pkttype", "cpu", "iifgroup", "oifgroup", "cgroup",
    "ipsec", "time", "day", "hour",
];

pub static CT: &[Key] = &[
    key("state", 0, &CT_STATE, 32),
    key("direction", 1, &CT_DIR, 8),
    key("status", 2, &CT_STATUS, 32),
    key("mark", 3, &MARK, 32),
    key("secmark", 4, &HOST_INTEGER, 32),
    key("expiration", 5, &TIME, 32),
    key("helper", 6, &STRING, 128),
    key("l3proto", 7, &NF_PROTO, 8),
    key("saddr", 8, &INVALID, 0),
    key("daddr", 9, &INVALID, 0),
    key("protocol", 10, &INET_PROTO, 8),
    key("proto-src", 11, &INET_SERVICE, 16),
    key("proto-dst", 12, &INET_SERVICE, 16),
    key("label", 13, &CT_LABEL, 128),
    key("packets", 14, &HOST_INTEGER, 64),
    key("bytes", 15, &HOST_INTEGER, 64),
    key("avgpkt", 16, &HOST_INTEGER, 64),
    key("zone", 17, &HOST_INTEGER, 16),
    key("event", 18, &CT_EVENT, 32),
    key("ip saddr", 19, &IPV4_ADDR, 32),
    key("ip daddr", 20, &IPV4_ADDR, 32),
    key("ip6 saddr", 21, &IPV6_ADDR, 128),
    key("ip6 daddr", 22, &IPV6_ADDR, 128),
    key("id", 23, &INTEGER, 32),
];

pub static RT: &[Key] = &[
    key("classid", 0, &REALM, 32),
    key("nexthop", 1, &IPV4_ADDR, 32),
    key("nexthop", 2, &IPV6_ADDR, 128),
    key("mtu", 3, &HOST_INTEGER, 16),
    key("ipsec", 4, &BOOLEAN, 8),
];

pub static SOCKET: &[Key] = &[
    key("transparent", 0, &INTEGER, 8),
    key("mark", 1, &MARK, 32),
    key("wildcard", 2, &INTEGER, 8),
    key("cgroupv2", 3, &CGROUPV2, 64),
];

/// The families of tables.
pub fn family(word: &str) -> Option<u8> {
    Some(match word {
        "ip" => 2,
        "ip6" => 10,
        "inet" => 1,
        "arp" => 3,
        "bridge" => 7,
        "netdev" => 5,
        _ => return None,
    })
}

pub fn family_word(family: u8) -> &'static str {
    match family {
        1 => "inet",
        2 => "ip",
        3 => "arp",
        5 => "netdev",
        7 => "bridge",
        10 => "ip6",
        _ => "unknown",
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number && self.ty.id == other.ty.id
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.word)
    }
}
