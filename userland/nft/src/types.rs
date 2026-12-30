//! The data types that values have, their words, and the numbers behind them.
use crate::lex::{self, quoted};
use crate::names::{Names, CONNLABELS};
use std::fmt::Write as _;
use std::net::{Ipv4Addr, Ipv6Addr};

/// Which end of a number comes first in a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// One byte, or several values.
    None,
    Host,
    Big,
}

/// How a value without a word of its own is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Decimal,
    /// Hexadecimal digits, as many as the type is long.
    Wide,
    /// Hexadecimal digits, as many as it takes.
    Hex,
    Text,
    Ip4,
    Ip6,
    Mac,
    Protocol,
    Service,
    Interface,
    Class,
    User,
    Group,
    /// A length of time, in milliseconds.
    Span,
    /// Nanoseconds since 1970.
    Date,
    Day,
    Hour,
    Label,
    Realm,
    DeviceGroup,
    Mark,
    Cgroup,
}

#[derive(Debug)]
pub struct Type {
    pub name: &'static str,
    pub about: &'static str,
    /// The kernel's number for the type of a set's key.
    pub id: u32,
    pub bits: u32,
    /// What the type is made from, as `describe` shows it.
    pub base: &'static str,
    pub order: Order,
    pub look: Look,
    /// The words of the type, where `describe` shows their numbers in hexadecimal digits.
    pub words: &'static [(&'static str, u64)],
    pub hex: bool,
}

impl PartialEq for Type {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.name == other.name
    }
}

impl Type {
    pub fn is_mask(&self) -> bool {
        self.base.starts_with("bitmask") || self.id == 3
    }
    pub fn is_text(&self) -> bool {
        self.look == Look::Text
    }
    pub fn is_integer(&self) -> bool {
        self.id == 4
    }
}

/// The type of a reference to a thing that has no value.
pub type Ref = &'static Type;

macro_rules! types {
    ($($id:ident = $name:literal, $about:literal, $n:literal, $bits:literal, $base:literal, $order:ident, $look:ident, $hex:literal, $words:expr;)*) => {
        $(pub static $id: Type = Type {
            name: $name, about: $about, id: $n, bits: $bits, base: $base,
            order: Order::$order, look: Look::$look, words: $words, hex: $hex,
        };)*
        /// Every type that a set may name.
        static TYPES: &[Ref] = &[$(&$id),*];
    };
}

const NONE: &[(&str, u64)] = &[];
/// The basetype that numbers have in common.
const INT: &str = "integer";

const PRESENCE: &[(&str, u64)] = &[("exists", 1), ("missing", 0)];

types! {
    INVALID = "invalid", "invalid", 0, 0, "", None, Decimal, false, NONE;
    VERDICT = "verdict", "netfilter verdict", 1, 0, "", None, Decimal, false, NONE;
    NF_PROTO = "nf_proto", "netfilter protocol", 2, 8, "integer", None, Decimal, false, &[("ipv4", 2), ("ipv6", 10)];
    BITMASK = "bitmask", "bitmask", 3, 0, "integer", Big, Hex, true, NONE;
    INTEGER = "integer", "integer", 4, 0, "", Big, Decimal, false, NONE;
    STRING = "string", "string", 5, 0, "", Host, Text, false, NONE;
    IPV4_ADDR = "ipv4_addr", "IPv4 address", 7, 32, "integer", Big, Ip4, false, NONE;
    IPV6_ADDR = "ipv6_addr", "IPv6 address", 8, 128, "integer", Big, Ip6, false, NONE;
    ETHER_ADDR = "ether_addr", "Ethernet address", 9, 48, "link layer address, integer", Big, Mac, false, NONE;
    ETHER_TYPE = "ether_type", "Ethernet protocol", 10, 16, "integer", Big, Wide, true,
        &[("ip", 0x0800), ("arp", 0x0806), ("ip6", 0x86dd), ("8021q", 0x8100), ("8021ad", 0x88a8), ("vlan", 0x8100)];
    ARP_OP = "arp_op", "ARP operation", 11, 16, "integer", Big, Decimal, true,
        &[("request", 1), ("reply", 2), ("rrequest", 3), ("rreply", 4), ("inrequest", 8), ("inreply", 9), ("nak", 10)];
    INET_PROTO = "inet_proto", "Internet protocol", 12, 8, "integer", None, Protocol, false, NONE;
    INET_SERVICE = "inet_service", "internet network service", 13, 16, "integer", Big, Service, false, NONE;
    ICMP_TYPE = "icmp_type", "ICMP type", 14, 8, "integer", Big, Decimal, false, &[
        ("echo-reply", 0), ("destination-unreachable", 3), ("source-quench", 4), ("redirect", 5),
        ("echo-request", 8), ("router-advertisement", 9), ("router-solicitation", 10), ("time-exceeded", 11),
        ("parameter-problem", 12), ("timestamp-request", 13), ("timestamp-reply", 14), ("info-request", 15),
        ("info-reply", 16), ("address-mask-request", 17), ("address-mask-reply", 18)];
    TCP_FLAG = "tcp_flag", "TCP flag", 15, 8, "bitmask, integer", Big, Hex, true, &[
        ("fin", 1), ("syn", 2), ("rst", 4), ("psh", 8), ("ack", 0x10), ("urg", 0x20), ("ecn", 0x40), ("cwr", 0x80)];
    DCCP_PKTTYPE = "dccp_pkttype", "DCCP packet type", 16, 4, "integer", None, Decimal, true, &[
        ("request", 0), ("response", 1), ("data", 2), ("ack", 3), ("dataack", 4), ("closereq", 5),
        ("close", 6), ("reset", 7), ("sync", 8), ("syncack", 9)];
    MH_TYPE = "mh_type", "Mobility Header Type", 17, 8, "integer", Big, Decimal, false, &[
        ("binding-refresh-request", 0), ("home-test-init", 1), ("careof-test-init", 2), ("home-test", 3),
        ("careof-test", 4), ("binding-update", 5), ("binding-acknowledgement", 6), ("binding-error", 7),
        ("fast-binding-update", 8), ("fast-binding-acknowledgement", 9), ("fast-binding-advertisement", 10),
        ("experimental-mobility-header", 11), ("home-agent-switch-message", 12)];
    TIME = "time", "relative time", 18, 32, "integer", Host, Span, false, NONE;
    MARK = "mark", "packet mark", 19, 32, "integer", Host, Mark, true, NONE;
    IFACE_INDEX = "iface_index", "network interface index", 20, 32, "integer", Host, Interface, false, NONE;
    IFACE_TYPE = "iface_type", "network interface type", 21, 16, "integer", Host, Decimal, true, &[
        ("ether", 1), ("ppp", 512), ("ipip", 768), ("ipip6", 769), ("loopback", 772), ("sit", 776), ("ipgre", 778)];
    REALM = "realm", "routing realm", 22, 32, "integer", Host, Realm, false, NONE;
    CLASSID = "classid", "TC classid", 23, 32, "integer", Host, Class, false, NONE;
    UID = "uid", "user ID", 24, 32, "integer", Host, User, false, NONE;
    GID = "gid", "group ID", 25, 32, "integer", Host, Group, false, NONE;
    CT_STATE = "ct_state", "conntrack state", 26, 32, "bitmask, integer", Host, Hex, true, &[
        ("invalid", 1), ("new", 8), ("established", 2), ("related", 4), ("untracked", 0x40)];
    CT_DIR = "ct_dir", "conntrack direction", 27, 8, "integer", None, Decimal, false, &[("original", 0), ("reply", 1)];
    CT_STATUS = "ct_status", "conntrack status", 28, 32, "bitmask, integer", Host, Hex, true, &[
        ("expected", 1), ("seen-reply", 2), ("assured", 4), ("confirmed", 8), ("snat", 0x10), ("dnat", 0x20),
        ("dying", 0x200)];
    ICMPV6_TYPE = "icmpv6_type", "ICMPv6 type", 29, 8, "integer", Big, Decimal, false, &[
        ("destination-unreachable", 1), ("packet-too-big", 2), ("time-exceeded", 3), ("parameter-problem", 4),
        ("echo-request", 128), ("echo-reply", 129), ("mld-listener-query", 130), ("mld-listener-report", 131),
        ("mld-listener-done", 132), ("mld-listener-reduction", 132), ("nd-router-solicit", 133),
        ("nd-router-advert", 134), ("nd-neighbor-solicit", 135), ("nd-neighbor-advert", 136),
        ("nd-redirect", 137), ("router-renumbering", 138), ("ind-neighbor-solicit", 141),
        ("ind-neighbor-advert", 142), ("mld2-listener-report", 143)];
    CT_LABEL = "ct_label", "conntrack label", 30, 128, "bitmask, integer", Host, Label, true, NONE;
    PKT_TYPE = "pkt_type", "packet type", 31, 8, "integer", Host, Decimal, false, &[
        ("host", 0), ("unicast", 0), ("broadcast", 1), ("multicast", 2), ("other", 3)];
    ICMP_CODE = "icmp_code", "icmp code", 32, 8, "integer", Big, Decimal, false, NONE;
    ICMPV6_CODE = "icmpv6_code", "icmpv6 code", 33, 8, "integer", Big, Decimal, false, NONE;
    ICMPX_CODE = "icmpx_code", "icmpx code", 34, 8, "integer", Big, Decimal, false, NONE;
    DEVGROUP = "devgroup", "devgroup name", 35, 32, "integer", Host, DeviceGroup, false, NONE;
    DSCP = "dscp", "Differentiated Services Code Point", 36, 6, "integer", Big, Wide, true, &[
        ("cs0", 0), ("cs1", 0x08), ("cs2", 0x10), ("cs3", 0x18), ("cs4", 0x20), ("cs5", 0x28), ("cs6", 0x30),
        ("cs7", 0x38), ("df", 0), ("be", 0), ("lephb", 1), ("af11", 0x0a), ("af12", 0x0c), ("af13", 0x0e),
        ("af21", 0x12), ("af22", 0x14), ("af23", 0x16), ("af31", 0x1a), ("af32", 0x1c), ("af33", 0x1e),
        ("af41", 0x22), ("af42", 0x24), ("af43", 0x26), ("va", 0x2c), ("ef", 0x2e)];
    ECN = "ecn", "Explicit Congestion Notification", 37, 2, "integer", Big, Hex, true,
        &[("not-ect", 0), ("ect1", 1), ("ect0", 2), ("ce", 3)];
    FIB_ADDRTYPE = "fib_addrtype", "fib address type", 38, 32, "integer", Host, Decimal, false, &[
        ("unspec", 0), ("unicast", 1), ("local", 2), ("broadcast", 3), ("anycast", 4), ("multicast", 5),
        ("blackhole", 6), ("unreachable", 7), ("prohibit", 8)];
    BOOLEAN = "boolean", "boolean type", 39, 1, "integer", None, Decimal, false, PRESENCE;
    // What a look at the routes answers: a whole register.
    FOUND = "boolean", "boolean type", 39, 32, "integer", Host, Decimal, false, PRESENCE;
    CT_EVENT = "ct_event", "conntrack event bits", 40, 32, "bitmask, integer", Host, Hex, true, &[
        ("new", 1), ("related", 2), ("destroy", 4), ("reply", 8), ("assured", 0x10), ("protoinfo", 0x20),
        ("helper", 0x40), ("mark", 0x80), ("seqadj", 0x100), ("secmark", 0x200), ("label", 0x400)];
    IFNAME = "ifname", "network interface name", 41, 128, "string", Host, Text, false, NONE;
    IGMP_TYPE = "igmp_type", "IGMP type", 42, 8, "integer", Big, Decimal, false, &[
        ("membership-query", 0x11), ("membership-report-v1", 0x12), ("membership-report-v2", 0x16),
        ("membership-report-v3", 0x22), ("leave-group", 0x17)];
    DATE = "time", "Relative time of packet reception", 43, 64, "integer", Host, Date, false, NONE;
    HOUR = "hour", "Hour of day of packet reception", 44, 32, "integer", Host, Hour, false, NONE;
    DAY = "day", "Day of week of packet reception", 45, 8, "integer", None, Day, false, &[
        ("Sunday", 0), ("Monday", 1), ("Tuesday", 2), ("Wednesday", 3), ("Thursday", 4), ("Friday", 5),
        ("Saturday", 6)];
    CGROUPV2 = "cgroupsv2", "cgroupsv2 path", 46, 64, "integer", Host, Cgroup, false, NONE;
}

/// A number that is written with hexadecimal digits.
pub static HEXADECIMAL: Type = Type { look: Look::Hex, base: INT, ..INTEGER_COPY };
/// The kind of a message of Multipath TCP.
pub static MPTCP: Type = Type {
    about: "mptcp option subtype",
    base: INT,
    words: &[
        ("mp-capable", 0),
        ("mp-join", 1),
        ("dss", 2),
        ("add-addr", 3),
        ("remove-addr", 4),
        ("mp-prio", 5),
        ("mp-fail", 6),
        ("mp-fastclose", 7),
        ("mp-tcprst", 8),
    ],
    ..INTEGER_COPY
};
/// A number that a register has in the order of this machine.
pub static HOST_INTEGER: Type = Type { order: Order::Host, ..INTEGER_COPY };
const INTEGER_COPY: Type = Type {
    name: "integer",
    about: "integer",
    id: 4,
    bits: 0,
    base: "",
    order: Order::Big,
    look: Look::Decimal,
    words: NONE,
    hex: false,
};

/// The type that a set names.
pub fn named(name: &str) -> Option<Ref> {
    let hidden = ["day", "hour"];
    TYPES.iter().copied().find(|t| t.name == name && !hidden.contains(&name))
}

pub fn numbered(id: u32) -> Option<Ref> {
    TYPES.iter().copied().find(|t| t.id == id)
}

/// The codes that a refusal names.
pub const ICMP_CODES: &[(&str, u64)] = &[
    ("net-unreachable", 0),
    ("host-unreachable", 1),
    ("prot-unreachable", 2),
    ("port-unreachable", 3),
    ("frag-needed", 4),
    ("net-prohibited", 9),
    ("host-prohibited", 10),
    ("admin-prohibited", 13),
];
pub const ICMPV6_CODES: &[(&str, u64)] = &[
    ("no-route", 0),
    ("admin-prohibited", 1),
    ("addr-unreachable", 3),
    ("port-unreachable", 4),
    ("policy-fail", 5),
    ("reject-route", 6),
];
pub const ICMPX_CODES: &[(&str, u64)] =
    &[("port-unreachable", 1), ("admin-prohibited", 3), ("no-route", 0), ("host-unreachable", 2)];

pub fn word_of(words: &'static [(&'static str, u64)], value: u64) -> Option<&'static str> {
    words.iter().find(|w| w.1 == value).map(|w| w.0)
}

/// What a value is after its text was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Number(u128),
    Text(String),
}

pub fn number(text: &str) -> Option<u128> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u128::from_str_radix(hex, 16).ok();
    }
    if text.starts_with('+') {
        return None;
    }
    match text.strip_prefix('0') {
        Some(octal) if !octal.is_empty() && octal.bytes().all(|b| (b'0'..=b'7').contains(&b)) => {
            u128::from_str_radix(octal, 8).ok()
        }
        _ => text.parse().ok(),
    }
}

pub fn most(bits: u32) -> u128 {
    if bits >= 128 { u128::MAX } else { (1 << bits) - 1 }
}

/// The word of a type that another one is most like, if half of it or more is the same.
fn near(ty: Ref, text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    let far = |w: &str| crate::parse::distance(&lower, &w.to_ascii_lowercase());
    let word = ty.words.iter().map(|w| w.0).min_by_key(|w| far(w))?;
    (far(word) <= word.len().max(text.len()) / 2).then_some(word)
}

/// Read a word or a number as a value of a type that is `bits` long.
pub fn parse(ty: Ref, text: &str, bits: u32, names: &Names) -> Result<Value, String> {
    if ty.is_text() {
        let hex = text.strip_prefix("0x").and_then(|h| u64::from_str_radix(h, 16).ok());
        return Ok(Value::Text(hex.map_or_else(|| text.into(), |n| n.to_string())));
    }
    let any = |n: u64| Ok(Value::Number(n.into()));
    if let (true, Some(n)) = (ty.id == BOOLEAN.id, number(text)) {
        return any(u64::from(n != 0));
    }
    let ranged = |what: &str| match number(text) {
        Some(n) if n <= most(bits) => Ok(Value::Number(n)),
        Some(_) => {
            let shown = if what.is_empty() { text } else { what };
            Err(if what.is_empty() {
                format!("Value {} exceeds valid range 0-{}", number(shown).unwrap_or(0), most(bits))
            } else {
                format!("{what} out of range")
            })
        }
        None if text.starts_with(|c: char| c.is_ascii_digit()) && text.bytes().all(|b| b.is_ascii_digit()) => {
            Err(format!("Value {text} exceeds valid range 0-{}", most(bits)))
        }
        None => Err(String::new()),
    };
    let symbol = |r: Result<Value, String>| match r {
        Err(why) if why.is_empty() => Err(match near(ty, text) {
            Some(word) => format!("Could not parse {} expression; did you you mean `{word}`?", ty.about),
            None => format!("Could not parse {}", ty.about),
        }),
        other => other,
    };
    if let Some(found) = ty.words.iter().find(|w| w.0.eq_ignore_ascii_case(text) && w.0.len() == text.len()) {
        if ty.look == Look::Day || found.0 == text {
            return any(found.1);
        }
    }
    let codes = match ty.id {
        32 => ICMP_CODES,
        33 => ICMPV6_CODES,
        34 => ICMPX_CODES,
        _ => NONE,
    };
    if let Some(found) = codes.iter().find(|w| w.0 == text) {
        return any(found.1);
    }
    match ty.look {
        Look::Ip4 => {
            if let Some(ip) = bu_inet::inet_aton(text.as_bytes()) {
                return Ok(Value::Number(u32::from(ip).into()));
            }
            names.address(text, false).map(Value::Number)
        }
        Look::Ip6 => {
            if let Ok(ip) = text.parse::<Ipv6Addr>() {
                return Ok(Value::Number(ip.into()));
            }
            names.address(text, true).map(Value::Number)
        }
        Look::Mac => {
            let parts: Option<Vec<u8>> =
                text.split(':').map(|p| u8::from_str_radix(p, 16).ok().filter(|_| p.len() <= 2)).collect();
            match parts {
                Some(p) if p.len() == 6 => {
                    Ok(Value::Number(p.iter().fold(0, |a, b| a << 8 | u128::from(*b))))
                }
                _ => symbol(ranged("")),
            }
        }
        Look::Protocol => match ranged("Protocol") {
            Err(why) if why.is_empty() => names
                .protocol(text)
                .map(|n| Value::Number(n.into()))
                .ok_or_else(|| "Could not resolve protocol name".into()),
            other => other,
        },
        Look::Service => match ranged("Service") {
            Err(why) if why.is_empty() => names.service(text).map(|n| Value::Number(n.into())).ok_or_else(|| {
                "Could not resolve service: Servname not supported for ai_socktype".into()
            }),
            other => other,
        },
        Look::Interface => match names.interface(text) {
            Some(index) => any(index.into()),
            None => match ranged("") {
                Err(why) if why.is_empty() => Err("Interface does not exist".into()),
                other => other,
            },
        },
        Look::User | Look::Group => {
            let user = ty.look == Look::User;
            match if user { names.user(text) } else { names.group(text) } {
                Some(id) => any(id.into()),
                None => match ranged("") {
                    Err(why) if why.is_empty() => {
                        Err(format!("{} does not exist", if user { "User" } else { "Group" }))
                    }
                    other => other,
                },
            }
        }
        Look::Class => {
            let half = |t: &str| {
                let t = t.strip_prefix("0x").unwrap_or(t);
                if t.is_empty() { Some(0) } else { u32::from_str_radix(t, 16).ok().filter(|n| *n <= 0xffff) }
            };
            match text {
                "none" => any(0),
                "root" => any(0xffff_ffff),
                _ => match text.split_once(':') {
                    Some((major, minor)) => half(major)
                        .zip(half(minor))
                        .map(|(a, b)| Value::Number((a << 16 | b).into()))
                        .ok_or_else(|| "Could not parse TC classid".into()),
                    None => symbol(ranged("")),
                },
            }
        }
        Look::Span => match span(text) {
            Some(ms) => any(ms),
            None => symbol(ranged("")),
        },
        Look::Date => names.date(text).map(|n| Value::Number(n.into())).ok_or_else(|| "Cannot parse date".into()),
        Look::Day => match number(text) {
            Some(n) if n <= 6 => Ok(Value::Number(n)),
            Some(_) => Err("Day of week must be between 0 and 6".into()),
            None => symbol(Err(String::new())),
        },
        Look::Hour => names.hour(text).map(|n| Value::Number(n.into())),
        Look::Realm | Look::DeviceGroup | Look::Mark | Look::Label => {
            let found = names.listed(ty.look, text);
            if let Some(n) = found {
                return Ok(Value::Number(if ty.look == Look::Label { bit(n)? } else { n.into() }));
            }
            if ty.look == Look::Label {
                return match number(text) {
                    Some(n) => bit(u32::try_from(n).unwrap_or(u32::MAX)).map(Value::Number),
                    None => Err(format!("{CONNLABELS}: could not parse conntrack label \"{text}\"")),
                };
            }
            symbol(ranged(""))
        }
        Look::Cgroup => {
            names.cgroup(text).map(|n| Value::Number(n.into())).ok_or_else(|| {
                format!("cgroupv2 path fails: {}", names.cgroup_trouble(text))
            })
        }
        _ => symbol(ranged("")),
    }
}

fn bit(n: u32) -> Result<u128, String> {
    if n < 128 { Ok(1 << n) } else { Err(format!("Value {n} exceeds valid range 0-127")) }
}

/// Read a length of time such as `1d2h` as milliseconds. A plain number counts seconds.
pub fn span(text: &str) -> Option<u64> {
    if let Some(n) = number(text) {
        return u64::try_from(n).ok()?.checked_mul(1000);
    }
    let units = [("d", 86_400_000), ("h", 3_600_000), ("m", 60_000), ("s", 1000), ("ms", 1)];
    let (mut rest, mut total, mut from) = (text, 0u64, 0);
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit()).filter(|n| *n > 0)?;
        let n: u64 = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        let word = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
        let at = units.iter().position(|u| u.0 == &rest[..word]).filter(|at| *at >= from)?;
        (rest, from) = (&rest[word..], at + 1);
        total = total.checked_add(n.checked_mul(units[at].1)?)?;
    }
    Some(total)
}

/// Milliseconds as the listing writes them: with `-n` and `-T`, seconds where they are whole.
pub fn show_span(ms: u64, how: Shown) -> String {
    if how.numeric_time {
        return if ms % 1000 == 0 { format!("{}s", ms / 1000) } else { format!("{ms}ms") };
    }
    let mut out = String::new();
    let mut rest = ms;
    for (unit, word) in [(86_400_000, "d"), (3_600_000, "h"), (60_000, "m"), (1000, "s"), (1, "ms")] {
        if rest >= unit {
            let _ = write!(out, "{}{word}", rest / unit);
            rest %= unit;
        }
    }
    if out.is_empty() { "0s".into() } else { out }
}

/// How the listing shows numbers that have a name.
#[derive(Clone, Copy, Debug, Default)]
pub struct Shown {
    pub services: bool,
    pub users: bool,
    pub numeric_priority: bool,
    pub numeric_protocol: bool,
    /// Addresses as the names of hosts.
    pub reverse: bool,
    pub stateless: bool,
    pub terse: bool,
    pub handles: bool,
    /// Lengths of time in seconds.
    pub numeric_time: bool,
    /// Words as numbers.
    pub numeric: bool,
    /// Numbers for all that the system or a file has a name for, and words where a number says
    /// something else.
    pub nameless: bool,
}

/// Whether a text of the listing stands in quotes.
enum Quotes {
    No,
    Always,
    /// Where it would not be read as one word.
    Needed,
}

/// The name that the system or a file has for a value. One that is read back as something else, or
/// as nothing, is no name for it.
fn name_of(ty: Ref, value: u128, bits: u32, names: &Names, how: Shown) -> Option<String> {
    let id = value as u32;
    let name = match ty.look {
        _ if how.nameless => None,
        Look::Protocol if !how.numeric_protocol => names.protocol_name(value as u8),
        Look::Service if how.services => names.service_name(value as u16),
        Look::Interface => names.interface_name(id).map(String::from),
        Look::User if how.users => names.user_name(id),
        Look::Group if how.users => names.group_name(id),
        Look::Realm | Look::DeviceGroup | Look::Label | Look::Mark if !how.numeric => names.listed_name(ty.look, id),
        Look::Cgroup => names.cgroup_name(value as u64),
        _ => None,
    }?;
    // A label is shown by the number of its bit.
    let is = if ty.look == Look::Label { bit(id).ok()? } else { value };
    matches!(parse(ty, &name, bits, names), Ok(Value::Number(n)) if n == is).then_some(name)
}

/// A value as the listing writes it. Every name goes through here, and into quotes where it has to.
pub fn show(ty: Ref, value: u128, bits: u32, names: &Names, how: Shown) -> String {
    let (text, quotes) = told(ty, value, bits, names, how);
    match quotes {
        Quotes::Always => quoted(&text),
        Quotes::Needed if !Names::is_protocol(&text) => lex::named(&text),
        _ => text,
    }
}
/// The same text for JSON, which has quotes of its own.
pub fn plain(ty: Ref, value: u128, bits: u32, names: &Names, how: Shown) -> String {
    told(ty, value, bits, names, how).0
}
fn told(ty: Ref, value: u128, bits: u32, names: &Names, how: Shown) -> (String, Quotes) {
    if let Some(name) = name_of(ty, value, bits, names, how) {
        return (name, if matches!(ty.look, Look::Protocol | Look::Mark) { Quotes::Needed } else { Quotes::Always });
    }
    let small = value as u64;
    let host = match ty.look {
        Look::Ip4 => named_host(names, how, Ipv4Addr::from(value as u32).into()),
        Look::Ip6 => named_host(names, how, Ipv6Addr::from(value).into()),
        _ => None,
    };
    if let Some(host) = host {
        return (host, Quotes::Needed);
    }
    let quotes = match ty.look {
        Look::Date | Look::Hour => Quotes::Always,
        Look::Day if !how.numeric && small < 7 => Quotes::Always,
        _ => Quotes::No,
    };
    (nameless(ty, value, bits, names, how), quotes)
}
/// A value with nothing but the words of its type.
fn nameless(ty: Ref, value: u128, bits: u32, names: &Names, how: Shown) -> String {
    if ty.id == BOOLEAN.id && (!how.numeric || how.nameless) {
        // The kernel's own answer may be any number.
        return if value == 0 { "missing" } else { "exists" }.into();
    }
    if !how.numeric {
        if let Some(word) = u64::try_from(value).ok().and_then(|v| word_of(ty.words, v)) {
            return word.into();
        }
    }
    let small = value as u64;
    match ty.look {
        Look::Hex => format!("0x{value:x}"),
        Look::Wide => {
            let width = bits.div_ceil(8) as usize * 2;
            format!("0x{value:0width$x}")
        }
        Look::Ip4 => Ipv4Addr::from(value as u32).to_string(),
        Look::Ip6 => {
            let ip = Ipv6Addr::from(value);
            let shown = if let [0, 0, 0, 0, 0, 0, a, b] = ip.segments() {
                // The library writes an address that ends in four bytes of IPv4 in that form.
                (a != 0).then(|| {
                    let four = Ipv4Addr::from(u32::from(a) << 16 | u32::from(b));
                    format!("::{four}")
                })
            } else {
                None
            };
            shown.unwrap_or_else(|| ip.to_string())
        }
        Look::Mac => {
            let bytes: Vec<_> = value.to_be_bytes()[10..].iter().map(|b| format!("{b:02x}")).collect();
            bytes.join(":")
        }
        Look::Class => match small {
            0 => "none".into(),
            0xffff_ffff => "root".into(),
            n => format!("{:0x}:{:0x}", n >> 16, n & 0xffff),
        },
        Look::Span => show_span(small, how),
        Look::Date => names.show_date(small),
        Look::Hour => names.show_hour(small),
        Look::Mark => format!("0x{value:08x}"),
        _ => value.to_string(),
    }
}

fn named_host(names: &Names, how: Shown, ip: std::net::IpAddr) -> Option<String> {
    how.reverse.then(|| names.host_name(ip)).flatten()
}

/// The bytes that a register has for a number.
pub fn bytes(value: u128, len: usize, order: Order) -> Vec<u8> {
    match order {
        Order::Host if cfg!(target_endian = "little") => {
            value.to_le_bytes().into_iter().chain(std::iter::repeat(0)).take(len).collect()
        }
        _ => {
            let all = value.to_be_bytes();
            match len.checked_sub(16) {
                Some(more) => vec![0; more].into_iter().chain(all).collect(),
                None => all[16 - len..].to_vec(),
            }
        }
    }
}

/// The number that bytes of a register stand for.
pub fn value_of(bytes: &[u8], order: Order) -> u128 {
    let add = |a: u128, b: &u8| a << 8 | u128::from(*b);
    match order {
        Order::Host if cfg!(target_endian = "little") => bytes.iter().rev().fold(0, add),
        _ => bytes.iter().fold(0, add),
    }
}
