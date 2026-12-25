//! What the address registries say about a network: IANA's lists of special
//! addresses for IPv4 and IPv6 (RFC 6890), and the kinds of RFC 4291.
use bu_inet::Cidr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Blocks, the smaller ones first where one is in another.
const V4: &[(Ipv4Addr, u8, &str)] = &[
    (Ipv4Addr::new(0, 0, 0, 0), 8, "This host on this network"),
    (Ipv4Addr::new(10, 0, 0, 0), 8, "Private Use"),
    (Ipv4Addr::new(100, 64, 0, 0), 10, "Shared Address Space"),
    (Ipv4Addr::new(127, 0, 0, 0), 8, "Loopback"),
    (Ipv4Addr::new(169, 254, 0, 0), 16, "Link Local"),
    (Ipv4Addr::new(172, 16, 0, 0), 12, "Private Use"),
    (
        Ipv4Addr::new(192, 0, 0, 0),
        29,
        "IPv4 Service Continuity Prefix",
    ),
    (Ipv4Addr::new(192, 0, 0, 8), 32, "IPv4 dummy address"),
    (
        Ipv4Addr::new(192, 0, 0, 9),
        32,
        "Port Control Protocol Anycast",
    ),
    (
        Ipv4Addr::new(192, 0, 0, 10),
        32,
        "Traversal Using Relays around NAT Anycast",
    ),
    (Ipv4Addr::new(192, 0, 0, 170), 31, "NAT64/DNS64 Discovery"),
    (Ipv4Addr::new(192, 0, 0, 0), 24, "IETF Protocol Assignments"),
    (
        Ipv4Addr::new(192, 0, 2, 0),
        24,
        "Documentation (TEST-NET-1)",
    ),
    (Ipv4Addr::new(192, 31, 196, 0), 24, "AS112-v4"),
    (Ipv4Addr::new(192, 52, 193, 0), 24, "AMT"),
    (
        Ipv4Addr::new(192, 88, 99, 0),
        24,
        "6 to 4 Relay Anycast (Deprecated)",
    ),
    (Ipv4Addr::new(192, 168, 0, 0), 16, "Private Use"),
    (
        Ipv4Addr::new(192, 175, 48, 0),
        24,
        "Direct Delegation AS112 Service",
    ),
    (Ipv4Addr::new(198, 18, 0, 0), 15, "Benchmarking"),
    (
        Ipv4Addr::new(198, 51, 100, 0),
        24,
        "Documentation (TEST-NET-2)",
    ),
    (
        Ipv4Addr::new(203, 0, 113, 0),
        24,
        "Documentation (TEST-NET-3)",
    ),
    (Ipv4Addr::new(224, 0, 0, 0), 4, "Multicast"),
    (Ipv4Addr::new(255, 255, 255, 255), 32, "Limited Broadcast"),
    (Ipv4Addr::new(240, 0, 0, 0), 4, "Reserved"),
];

const fn v6(a: u16, b: u16, c: u16) -> Ipv6Addr {
    Ipv6Addr::new(a, b, c, 0, 0, 0, 0, 0)
}
const V6: &[(Ipv6Addr, u8, &str)] = &[
    (Ipv6Addr::LOCALHOST, 128, "Loopback Address"),
    (Ipv6Addr::UNSPECIFIED, 128, "Unspecified Address"),
    (
        Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0, 0),
        96,
        "IPv4-mapped Address",
    ),
    (v6(0x64, 0xff9b, 0), 96, "IPv4-IPv6 Translat."),
    (v6(0x64, 0xff9b, 1), 48, "IPv4-IPv6 Translat."),
    (v6(0x100, 0, 0), 64, "Discard-Only Address Block"),
    (v6(0x2001, 0, 0), 32, "TEREDO"),
    (
        Ipv6Addr::new(0x2001, 1, 0, 0, 0, 0, 0, 1),
        128,
        "Port Control Protocol Anycast",
    ),
    (
        Ipv6Addr::new(0x2001, 1, 0, 0, 0, 0, 0, 2),
        128,
        "Traversal Using Relays around NAT Anycast",
    ),
    (v6(0x2001, 2, 0), 48, "Benchmarking"),
    (v6(0x2001, 3, 0), 32, "AMT"),
    (v6(0x2001, 4, 0x112), 48, "AS112-v6"),
    (v6(0x2001, 0x10, 0), 28, "Deprecated (previously ORCHID)"),
    (v6(0x2001, 0x20, 0), 28, "ORCHIDv2"),
    (v6(0x2001, 0, 0), 23, "IETF Protocol Assignments"),
    (v6(0x2001, 0xdb8, 0), 32, "Documentation"),
    (v6(0x2002, 0, 0), 16, "6to4"),
    (
        v6(0x2620, 0x4f, 0x8000),
        48,
        "Direct Delegation AS112 Service",
    ),
    (v6(0x2000, 0, 0), 3, "Global Unicast"),
    (v6(0xfc00, 0, 0), 7, "Unique Local Unicast"),
    (v6(0xfe80, 0, 0), 10, "Link-Scoped Unicast"),
    (v6(0xff00, 0, 0), 8, "Multicast"),
];

/// The first block that the network is in. For IPv4, and for the three blocks
/// of IPv6 that the first bytes tell apart, the first address decides, so a
/// larger network that starts there has the name of the block too.
pub fn space(net: Cidr) -> &'static str {
    match net.network() {
        IpAddr::V4(start) => V4
            .iter()
            .find(|(block, bits, _)| within(start.into(), (*block).into(), *bits))
            .map_or("Internet", |(.., name)| name),
        IpAddr::V6(start) => V6
            .iter()
            .find(|(block, bits, _)| {
                let by_start = matches!(block.segments()[0], 0x2002 | 0xfc00 | 0xfe80);
                (by_start || net.prefix_len() >= *bits)
                    && within(start.into(), (*block).into(), *bits)
            })
            .map_or("Reserved", |(.., name)| name),
    }
}
fn within(address: IpAddr, block: IpAddr, bits: u8) -> bool {
    Cidr::new(address, bits).is_some_and(|net| net.network() == block)
}

/// The class of the days before prefixes (RFC 791 and RFC 1112), and the
/// length of its network part. D and E have none, and get that of C.
pub fn class(ip: Ipv4Addr) -> (char, u8) {
    match ip.octets()[0] {
        0..=127 => ('A', 8),
        128..=191 => ('B', 16),
        192..=223 => ('C', 24),
        224..=239 => ('D', 24),
        240..=255 => ('E', 24),
    }
}
