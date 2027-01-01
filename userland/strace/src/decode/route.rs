//! Messages of NETLINK_ROUTE about interfaces, addresses, routes, and neighbors: rtnetlink(7).
use super::sockets::{hardware, in_order, interface};
use crate::options::Names;
use crate::show::{Record, Show};
use bu_calls::*;
use std::net::Ipv4Addr;

/// Shows the value of an attribute: its name, its data, and the address family of the message.
pub type Value = fn(&mut Show<'_>, &str, &[u8], u8);

/// What follows the header of a message, if its kind is known here.
pub fn body(show: &mut Show<'_>, kind: u16, bytes: &[u8]) -> bool {
    let (prefix, size): (_, usize) = match kind {
        // RTM_NEWLINK and those that follow, RTM_NEWADDR, RTM_GETMULTICAST, RTM_GETANYCAST, RTM_NEWROUTE, RTM_NEWNEIGH.
        16..=19 => ("ifi", 16),
        20..=22 | 58 | 62 => ("ifa", 8),
        24..=26 => ("rtm", 12),
        28..=30 => ("ndm", 12),
        _ => return false,
    };
    let part = Record(bytes);
    let family = part.u8(0);
    show.put("{");
    show.field(&format!("{prefix}_family"));
    show.choice(AF, u64::from(family), "AF_???");
    if bytes.len() < size {
        show.rest();
        show.put("}");
        return true;
    }
    let number = |show: &mut Show<'_>, name: &str, value: u64| {
        show.field(&format!("{prefix}_{name}"));
        show.number(value);
    };
    let (set, unknown, value): (Set, _, Value) = match prefix {
        "ifi" => {
            show.field("ifi_type");
            show.choice(ARPHRD, u64::from(part.u16(2)), "ARPHRD_???");
            show.field("ifi_index");
            interface(show, part.u32(4));
            show.field("ifi_flags");
            show.flags(IFF, u64::from(part.u32(8)), "IFF_???");
            show.field("ifi_change");
            show.hex(u64::from(part.u32(12)));
            (IFLA, "IFLA_???", link)
        }
        "ifa" => {
            number(show, "prefixlen", u64::from(part.u8(1)));
            show.field("ifa_flags");
            show.flags(IFA_FLAG, u64::from(part.u8(2)), "IFA_F_???");
            show.field("ifa_scope");
            show.choice(RT_SCOPE, u64::from(part.u8(3)), "");
            show.field("ifa_index");
            interface(show, part.u32(4));
            (IFA, "IFA_???", address)
        }
        "rtm" => {
            number(show, "dst_len", u64::from(part.u8(1)));
            number(show, "src_len", u64::from(part.u8(2)));
            show.field("rtm_tos");
            show.flags(IPTOS, u64::from(part.u8(3)), "IPTOS_TOS_???");
            show.field("rtm_table");
            show.choice(RT_TABLE, u64::from(part.u8(4)), "");
            show.field("rtm_protocol");
            show.choice(RTPROT, u64::from(part.u8(5)), "RTPROT_???");
            show.field("rtm_scope");
            show.choice(RT_SCOPE, u64::from(part.u8(6)), "");
            show.field("rtm_type");
            show.choice(RTN, u64::from(part.u8(7)), "RTN_???");
            show.field("rtm_flags");
            show.flags(RTM_FLAG, u64::from(part.u32(8)), "RTM_F_???");
            (RTA, "RTA_???", route)
        }
        _ => {
            show.field("ndm_ifindex");
            interface(show, part.u32(4));
            show.field("ndm_state");
            show.flags(NUD, u64::from(part.u16(8)), "NUD_???");
            show.field("ndm_flags");
            show.flags(NTF, u64::from(part.u8(10)), "NTF_???");
            show.field("ndm_type");
            show.choice(RTN, u64::from(part.u8(11)), "RTN_???");
            (NDA, "NDA_???", neighbor)
        }
    };
    show.put("}");
    if bytes.len() > size {
        show.put(", ");
        attributes(show, &bytes[size..], family, set, unknown, value);
    }
    true
}

/// Where the attribute after the first one of these begins, or 0.
pub fn after(bytes: &[u8]) -> usize {
    let length = usize::from(Record(bytes).u16(0));
    let next = length.next_multiple_of(4);
    if bytes.len() < 4 || length < 4 || next >= bytes.len() { 0 } else { next }
}
/// A row of struct nlattr, each with its value. One alone has no brackets of its own around it.
pub fn attributes(show: &mut Show<'_>, bytes: &[u8], family: u8, set: Set, unknown: &str, value: Value) {
    let several = after(bytes) != 0;
    if several {
        show.put("[");
    }
    let mut rest = bytes;
    let mut count = 0;
    loop {
        if count != 0 {
            show.put(", ");
        }
        if several && show.short && count == show.config.length {
            show.put("...");
            break;
        }
        count += 1;
        if rest.len() < 4 {
            show.quoted_in_hex(rest);
            break;
        }
        attribute(show, rest, family, set, unknown, value);
        match after(rest) {
            0 => break,
            next => rest = &rest[next..],
        }
    }
    if several {
        show.put("]");
    }
}
fn attribute(show: &mut Show<'_>, bytes: &[u8], family: u8, set: Set, unknown: &str, value: Value) {
    const TYPE: Set = &[("NLA_F_NESTED", 0x8000), ("NLA_F_NET_BYTEORDER", 0x4000)];
    let head = Record(bytes);
    let length = usize::from(head.u16(0));
    let (flags, kind) = (u64::from(head.u16(2) & 0xc000), u64::from(head.u16(2) & 0x3fff));
    // What is cut off is not shown.
    let end = length.min(bytes.len());
    let has_value = end > 4;
    show.put(if has_value { "[{" } else { "{" });
    show.field("nla_len");
    show.number(length as u64);
    show.field("nla_type");
    if flags != 0 {
        show.flags(TYPE, flags, "NLA_F_???");
        show.put("|");
    }
    show.choice(set, kind, unknown);
    show.put("}");
    if has_value {
        show.put(", ");
        let name = set.iter().find(|known| known.1 == kind).map_or("", |known| known.0);
        value(show, name, &bytes[4..end], family);
        show.put("]");
    }
}

/// A number of the size that the attribute has to have. Of another size it is only bytes.
pub fn number(show: &mut Show<'_>, data: &[u8], size: usize) -> Option<u64> {
    let part = Record(data);
    let value = match size {
        _ if data.len() < size => None,
        1 => Some(u64::from(part.u8(0))),
        2 => Some(u64::from(part.u16(0))),
        8 => Some(part.u64(0)),
        _ => Some(u64::from(part.u32(0))),
    };
    if value.is_none() {
        show.quoted_in_hex(data);
    }
    value
}
pub fn plain(show: &mut Show<'_>, data: &[u8], size: usize) {
    if let Some(value) = number(show, data, size) {
        show.number(value);
    }
}
pub fn device(show: &mut Show<'_>, data: &[u8]) {
    if let Some(index) = number(show, data, 4) {
        interface(show, index as u32);
    }
}
/// An address of the family of the message.
pub fn host(show: &mut Show<'_>, data: &[u8], family: u8) {
    if let (2, Some(&bytes)) = (family, data.first_chunk::<4>()) {
        in_order(show, &bytes, |show| show.write(format_args!("inet_addr(\"{}\")", Ipv4Addr::from(bytes))));
    } else if let (10, Some(&bytes)) = (family, data.first_chunk::<16>()) {
        let address = super::sockets::written(bytes);
        in_order(show, &bytes, |show| show.write(format_args!("inet_pton(AF_INET6, \"{address}\")")));
    } else {
        show.quoted_in_hex(data);
    }
}
/// A text, of which the zero at the end goes without saying.
pub fn text(show: &mut Show<'_>, data: &[u8]) {
    let shown = &data[..show.config.length.min(data.len())];
    let whole = shown.strip_suffix(&[0]);
    show.quoted(whole.unwrap_or(shown));
    if whole.is_none() {
        show.put("...");
    }
}
/// The numbers of a structure, one after the other, of which the first ones have to be there.
pub fn numbers(show: &mut Show<'_>, data: &[u8], names: &[&str], size: usize) {
    if data.len() < size * names.len().min(23) {
        return show.quoted_in_hex(data);
    }
    let part = Record(data);
    show.put("{");
    for (index, name) in names.iter().enumerate().take_while(|(index, _)| (index + 1) * size <= data.len()) {
        show.field(name);
        show.number(if size == 8 { part.u64(index * 8) } else { u64::from(part.u32(index * 4)) });
    }
    show.put("}");
}

fn link(show: &mut Show<'_>, name: &str, data: &[u8], family: u8) {
    const STATS: &[&str] = &[
        "rx_packets",
        "tx_packets",
        "rx_bytes",
        "tx_bytes",
        "rx_errors",
        "tx_errors",
        "rx_dropped",
        "tx_dropped",
        "multicast",
        "collisions",
        "rx_length_errors",
        "rx_over_errors",
        "rx_crc_errors",
        "rx_frame_errors",
        "rx_fifo_errors",
        "rx_missed_errors",
        "tx_aborted_errors",
        "tx_carrier_errors",
        "tx_fifo_errors",
        "tx_heartbeat_errors",
        "tx_window_errors",
        "rx_compressed",
        "tx_compressed",
        "rx_nohandler",
        "rx_otherhost_dropped",
    ];
    match name {
        "IFLA_ADDRESS" | "IFLA_BROADCAST" | "IFLA_PERM_ADDRESS" => hardware(show, data),
        "IFLA_IFNAME" | "IFLA_QDISC" | "IFLA_IFALIAS" | "IFLA_PHYS_PORT_NAME" | "IFLA_ALT_IFNAME"
        | "IFLA_PARENT_DEV_NAME" | "IFLA_PARENT_DEV_BUS_NAME" => text(show, data),
        "IFLA_TXQLEN" | "IFLA_MTU" | "IFLA_MIN_MTU" | "IFLA_MAX_MTU" | "IFLA_GROUP" | "IFLA_PROMISCUITY"
        | "IFLA_ALLMULTI" | "IFLA_NUM_TX_QUEUES" | "IFLA_NUM_RX_QUEUES" | "IFLA_GSO_MAX_SEGS" | "IFLA_GSO_MAX_SIZE"
        | "IFLA_GRO_MAX_SIZE" | "IFLA_GSO_IPV4_MAX_SIZE" | "IFLA_GRO_IPV4_MAX_SIZE" | "IFLA_TSO_MAX_SIZE"
        | "IFLA_TSO_MAX_SEGS" | "IFLA_CARRIER_CHANGES" | "IFLA_CARRIER_UP_COUNT" | "IFLA_CARRIER_DOWN_COUNT"
        | "IFLA_WEIGHT" | "IFLA_NUM_VF" | "IFLA_NET_NS_PID" | "IFLA_NET_NS_FD" | "IFLA_LINK_NETNSID" | "IFLA_IF_NETNSID"
        | "IFLA_NEW_NETNSID" | "IFLA_MASTER" => plain(show, data, 4),
        "IFLA_OPERSTATE" | "IFLA_LINKMODE" | "IFLA_CARRIER" | "IFLA_PROTO_DOWN" => plain(show, data, 1),
        "IFLA_LINK" | "IFLA_NEW_IFINDEX" => device(show, data),
        "IFLA_EVENT" => {
            if let Some(event) = number(show, data, 4) {
                show.choice(IFLA_EVENT, event, "IFLA_EVENT_???");
            }
        }
        "IFLA_EXT_MASK" => {
            if let Some(flags) = number(show, data, 4) {
                show.flags(RTEXT_FILTER, flags, "RTEXT_FILTER_???");
            }
        }
        "IFLA_STATS" => numbers(show, data, STATS, 4),
        "IFLA_STATS64" => numbers(show, data, STATS, 8),
        "IFLA_MAP" if data.len() >= 28 => {
            let map = Record(data);
            show.put("{");
            for (name, at) in [("mem_start", 0), ("mem_end", 8), ("base_addr", 16)] {
                show.field(name);
                show.hex(map.u64(at));
            }
            show.field("irq");
            show.number(u64::from(map.u16(24)));
            for (name, at) in [("dma", 26), ("port", 27)] {
                show.field(name);
                show.number(u64::from(map.u8(at)));
            }
            show.put("}");
        }
        "IFLA_XDP" => attributes(show, data, family, IFLA_XDP, "IFLA_XDP_???", |show, name, data, _| match name {
            "IFLA_XDP_ATTACHED" => {
                if let Some(value) = number(show, data, 1) {
                    show.choice(XDP_ATTACHED, value, "XDP_ATTACHED_???");
                }
            }
            "IFLA_XDP_FLAGS" => {
                if let Some(flags) = number(show, data, 4) {
                    show.flags(XDP_FLAGS, flags, "XDP_FLAGS_???");
                }
            }
            "" => show.quoted_in_hex(data),
            _ => plain(show, data, 4),
        }),
        "IFLA_LINKINFO" => attributes(show, data, family, IFLA_INFO, "IFLA_INFO_???", |show, name, data, _| match name {
            "IFLA_INFO_KIND" | "IFLA_INFO_SLAVE_KIND" => show.held_in(data),
            _ => show.quoted_in_hex(data),
        }),
        // For a bridge, the attributes are others.
        "IFLA_AF_SPEC" if family == 0 => attributes(show, data, family, AF, "AF_???", |show, name, data, family| match name {
            "AF_INET" => attributes(show, data, family, IFLA_INET, "IFLA_INET_???", |show, name, data, _| match name {
                "IFLA_INET_CONF" => settings(show, data, IPV4_DEVCONF, 1),
                _ => show.quoted_in_hex(data),
            }),
            "AF_INET6" => attributes(show, data, family, IFLA_INET6, "IFLA_INET6_???", link6),
            _ => show.quoted_in_hex(data),
        }),
        _ => show.quoted_in_hex(data),
    }
}
fn link6(show: &mut Show<'_>, name: &str, data: &[u8], _: u8) {
    match name {
        "IFLA_INET6_FLAGS" => {
            if let Some(flags) = number(show, data, 4) {
                show.flags(IF_STATE, flags, "IF_???");
            }
        }
        "IFLA_INET6_CONF" => settings(show, data, DEVCONF, 0),
        "IFLA_INET6_CACHEINFO" => {
            numbers(show, data, &["max_reasm_len", "tstamp", "reachable_time", "retrans_time"], 4);
        }
        "IFLA_INET6_TOKEN" => host(show, data, 10),
        "IFLA_INET6_ADDR_GEN_MODE" => {
            if let Some(value) = number(show, data, 1) {
                show.choice(ADDR_GEN, value, "IN6_ADDR_GEN_MODE_???");
            }
        }
        _ => show.quoted_in_hex(data),
    }
}
/// The settings of an interface, by their numbers, of which the first one is `first`.
fn settings(show: &mut Show<'_>, data: &[u8], set: Set, first: u64) {
    show.put("[");
    for (index, value) in data.chunks_exact(4).enumerate() {
        show.next();
        if show.short && index == show.config.length {
            show.put("...");
            break;
        }
        show.put("[");
        let index = index as u64;
        match set.iter().find(|known| known.1 == index + first) {
            Some((name, _)) => show.named(
                |show| show.number(index),
                |show| {
                    show.put(name);
                    show.put(if first == 0 { "" } else { "-1" });
                },
            ),
            None => {
                show.number(index);
                if show.names != Names::Raw {
                    show.put(if first == 0 { " /* DEVCONF_??? */" } else { " /* IPV4_DEVCONF_??? */" });
                }
            }
        }
        show.put("]=");
        show.signed(i64::from(Record(value).i32(0)));
    }
    show.put("]");
}

fn address(show: &mut Show<'_>, name: &str, data: &[u8], family: u8) {
    match name {
        "IFA_ADDRESS" | "IFA_LOCAL" | "IFA_BROADCAST" | "IFA_ANYCAST" | "IFA_MULTICAST" => host(show, data, family),
        "IFA_LABEL" => text(show, data),
        "IFA_FLAGS" => {
            if let Some(flags) = number(show, data, 4) {
                show.flags(IFA_FLAG, flags, "IFA_F_???");
            }
        }
        "IFA_CACHEINFO" => {
            numbers(show, data, &["ifa_prefered", "ifa_valid", "cstamp", "tstamp"], 4);
        }
        "IFA_RT_PRIORITY" | "IFA_TARGET_NETNSID" => plain(show, data, 4),
        _ => show.quoted_in_hex(data),
    }
}

/// A number of any size up to 8 bytes.
pub fn small(data: &[u8]) -> Option<u64> {
    let mut bytes = [0; 8];
    bytes.get_mut(..data.len())?.copy_from_slice(data);
    Some(u64::from_le_bytes(bytes))
}
pub fn protocol(show: &mut Show<'_>, data: &[u8]) {
    match small(data) {
        Some(protocol) => show.choice(IPPROTO, protocol, "IPPROTO_???"),
        None => show.quoted_in_hex(data),
    }
}
fn route(show: &mut Show<'_>, name: &str, data: &[u8], family: u8) {
    match name {
        "RTA_DST" | "RTA_SRC" | "RTA_GATEWAY" | "RTA_PREFSRC" | "RTA_NEWDST" => host(show, data, family),
        "RTA_IIF" | "RTA_OIF" => device(show, data),
        "RTA_PRIORITY" | "RTA_PROTOINFO" | "RTA_MARK" | "RTA_UID" | "RTA_FLOW" => plain(show, data, 4),
        "RTA_PREF" | "RTA_TTL_PROPAGATE" => plain(show, data, 1),
        "RTA_SPORT" | "RTA_DPORT" => plain(show, data, 2),
        "RTA_IP_PROTO" => protocol(show, data),
        "RTA_ENCAP_TYPE" => {
            if let Some(kind) = number(show, data, 2) {
                show.choice(LWTUNNEL_ENCAP, kind, "LWTUNNEL_ENCAP_???");
            }
        }
        "RTA_VIA" if data.len() > 2 => {
            let family = Record(data).u16(0);
            show.put("{");
            show.field("rtvia_family");
            show.choice(AF, u64::from(family), "AF_???");
            show.field("rtvia_addr");
            host(show, &data[2..], family as u8);
            show.put("}");
        }
        "RTA_TABLE" => {
            if let Some(table) = number(show, data, 4) {
                show.choice(RT_TABLE, table, "");
            }
        }
        "RTA_CACHEINFO" if data.len() >= 32 => {
            let part = Record(data);
            show.put("{");
            for (index, name) in ["clntref", "lastuse", "expires", "error", "used", "id", "ts", "tsage"].iter().enumerate() {
                show.field(&format!("rta_{name}"));
                show.number(u64::from(part.u32(index * 4)));
            }
            show.put("}");
        }
        "RTA_METRICS" => attributes(show, data, family, RTAX, "RTAX_???", |show, name, data, _| match name {
            "RTAX_CC_ALGO" => text(show, data),
            "" => show.quoted_in_hex(data),
            _ => plain(show, data, 4),
        }),
        "RTA_MULTIPATH" if data.len() >= 8 => hops(show, data, family),
        _ => show.quoted_in_hex(data),
    }
}

/// The hops of a route: each struct rtnexthop, with the attributes that belong to it.
fn hops(show: &mut Show<'_>, mut rest: &[u8], family: u8) {
    let mut count = 0;
    let start = show.text.len();
    while rest.len() >= 8 {
        if count != 0 {
            show.put(", ");
        }
        count += 1;
        let hop = Record(rest);
        let length = usize::from(hop.u16(0));
        let end = length.min(rest.len());
        show.put(if end > 8 { "[{" } else { "{" });
        show.field("rtnh_len");
        show.number(length as u64);
        show.field("rtnh_flags");
        show.flags(RTNH_FLAG, u64::from(hop.u8(2)), "RTNH_F_???");
        show.field("rtnh_hops");
        show.number(u64::from(hop.u8(3)));
        show.field("rtnh_ifindex");
        interface(show, hop.u32(4));
        show.put("}");
        if end > 8 {
            show.put(", ");
            // No hop has hops of its own. A program that says so would lead strace deeper and deeper.
            attributes(show, &rest[8..end], family, RTA, "RTA_???", |show, name, data, family| match name {
                "RTA_MULTIPATH" => show.quoted_in_hex(data),
                _ => route(show, name, data, family),
            });
            show.put("]");
        }
        if length < 8 {
            break;
        }
        rest = rest.get(length.next_multiple_of(4)..).unwrap_or_default();
    }
    if count > 1 {
        show.text.insert(start, b'[');
        show.put("]");
    }
}

fn neighbor(show: &mut Show<'_>, name: &str, data: &[u8], family: u8) {
    match name {
        "NDA_DST" => host(show, data, family),
        "NDA_LLADDR" => hardware(show, data),
        "NDA_CACHEINFO" => {
            numbers(show, data, &["ndm_confirmed", "ndm_used", "ndm_updated", "ndm_refcnt"], 4);
        }
        "NDA_PROBES" | "NDA_VNI" | "NDA_SRC_VNI" | "NDA_LINK_NETNSID" | "NDA_NH_ID" => plain(show, data, 4),
        "NDA_PORT" if data.len() >= 2 => {
            in_order(show, &data[..2], |show| show.write(format_args!("htons({})", u16::from_be(Record(data).u16(0)))));
        }
        "NDA_PROTOCOL" => protocol(show, data),
        "NDA_VLAN" => plain(show, data, 2),
        "NDA_IFINDEX" | "NDA_MASTER" => device(show, data),
        _ => show.quoted_in_hex(data),
    }
}
