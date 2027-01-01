//! Sockets: addresses, messages, options, and the headers of netlink messages.
use super::files::pieces;
use super::process::filter;
use crate::fds::Netlink;
use crate::show::{Record, Show};
use bu_calls::*;
use std::net::{Ipv4Addr, Ipv6Addr};

/// The type and the protocol of socket(2) and socketpair(2).
pub fn kind(show: &mut Show<'_>, value: u64) {
    let value = value & 0xffff_ffff;
    let kind = value & 15;
    if kind != 0 {
        show.choice(SOCK, kind, "SOCK_???");
        let flags = value & !15;
        if flags != 0 {
            show.put("|");
            show.flags(SOCK_FLAGS, flags, "SOCK_???");
        }
    } else {
        show.flags(SOCK_FLAGS, value, "SOCK_???");
    }
}
pub fn protocol(show: &mut Show<'_>, value: u64) {
    match show.arguments[0] as u32 {
        2 | 10 => show.choice32(IPPROTO, value, "IPPROTO_???"),
        16 => show.choice32(NETLINK, value, "NETLINK_???"),
        17 => frame(show, value as u16),
        29 => show.choice32(PROTO_CAN, value, "CAN_???"),
        31 => show.choice32(BTPROTO, value, "BTPROTO_???"),
        _ => show.number(value),
    }
}
/// A protocol of an Ethernet frame, which stands in the order of the network.
fn frame(show: &mut Show<'_>, value: u16) {
    in_order(show, &value.to_ne_bytes(), |show| {
        show.put("htons(");
        show.choice(ETH_P, u64::from(u16::from_be(value)), "ETH_P_???");
        show.put(")");
    });
}
pub fn message_flags(show: &mut Show<'_>, value: u64) {
    show.flags(MSG_FLAGS, value & 0xffff_ffff, "MSG_???");
}

// Addresses.

/// Bytes in the order of the network, which are the number that -X raw shows.
pub fn in_order(show: &mut Show<'_>, bytes: &[u8], name: impl FnOnce(&mut Show<'_>)) {
    show.named(|show| show.all_in_hex(bytes), |show| show.with_names(name));
}
pub fn four(show: &mut Show<'_>, address: Record<'_>, at: usize) {
    let bytes: [u8; 4] = address.u32(at).to_ne_bytes();
    in_order(show, &bytes, |show| show.write(format_args!("inet_addr(\"{}\")", Ipv4Addr::from(bytes))));
}
/// An address as inet_ntop(3) writes it: one that ends with an address of 4 bytes has that in its own form.
pub fn written(bytes: [u8; 16]) -> String {
    let address = Ipv6Addr::from(bytes);
    if bytes[..12] == [0; 12] && bytes[12..14] != [0; 2] {
        return format!("::{}", Ipv4Addr::from([bytes[12], bytes[13], bytes[14], bytes[15]]));
    }
    address.to_string()
}
pub fn sixteen(show: &mut Show<'_>, address: Record<'_>, at: usize, name: &str) -> Ipv6Addr {
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&[address.u64(at).to_ne_bytes(), address.u64(at + 8).to_ne_bytes()].concat());
    let address = written(bytes);
    match show.names {
        crate::options::Names::Abbreviated => show.write(format_args!("inet_pton(AF_INET6, \"{address}\", &{name})")),
        _ => {
            show.put(name);
            show.put("=");
            in_order(show, &bytes, |show| show.write(format_args!("inet_pton(AF_INET6, \"{address}\")")));
        }
    }
    Ipv6Addr::from(bytes)
}
pub fn port(show: &mut Show<'_>, address: Record<'_>, at: usize) {
    let port = address.u16(at);
    in_order(show, &port.to_ne_bytes(), |show| show.write(format_args!("htons({})", u16::from_be(port))));
}
/// The name of a network interface by its number, unless the program is on another network than strace.
pub fn interface(show: &mut Show<'_>, index: u32) {
    let is_known = index != 0 && show.shares("net");
    match is_known.then(|| bu_sys::icmp6::interface_name(index)).flatten() {
        Some(name) => show.named(
            |show| show.number(u64::from(index)),
            |show| {
                show.put("if_nametoindex(");
                show.quoted(&name);
                show.put(")");
            },
        ),
        None => show.number(u64::from(index)),
    }
}
/// The six bytes of a hardware address.
pub fn hardware(show: &mut Show<'_>, bytes: &[u8]) {
    in_order(show, bytes, |show| {
        for (index, byte) in bytes.iter().enumerate() {
            show.write(format_args!("{}{byte:02x}", if index == 0 { "" } else { ":" }));
        }
    });
}

/// struct sockaddr of a length that is known, or its address where it can't be read.
pub fn address(show: &mut Show<'_>, place: u64, length: u64) {
    if place == 0 || !show.follow || length < 2 {
        return show.pointer(place);
    }
    // struct sockaddr_storage is the longest.
    let mut bytes = vec![0; length.min(128) as usize];
    if show.read(place, &mut bytes) < bytes.len() {
        return show.pointer(place);
    }
    show.put("{");
    address_of(show, &bytes);
    show.put("}");
}
pub fn address_of(show: &mut Show<'_>, bytes: &[u8]) {
    let length = bytes.len();
    let address = Record(bytes);
    let family = u64::from(address.u16(0));
    show.field("sa_family");
    show.choice(AF, family, "AF_???");
    if length == 2 {
        return;
    }
    match family {
        1 => {
            show.field("sun_path");
            let path = &bytes[2..];
            if path[0] == 0 {
                show.put("@");
                show.quoted(&path[1..]);
            } else {
                show.quoted(path.split(|&byte| byte == 0).next().unwrap_or_default());
            }
        }
        2 if length >= 16 => {
            show.field("sin_port");
            port(show, address, 2);
            show.field("sin_addr");
            four(show, address, 4);
        }
        10 if length >= 24 => {
            show.field("sin6_port");
            port(show, address, 2);
            show.field("sin6_flowinfo");
            let flow = address.u32(4);
            in_order(show, &flow.to_ne_bytes(), |show| show.write(format_args!("htonl({})", u32::from_be(flow))));
            show.next();
            let host = sixteen(show, address, 8, "sin6_addr");
            if length >= 28 {
                show.field("sin6_scope_id");
                // Only these addresses belong to one interface: fe80::/10, and ff02::/16.
                if host.segments()[0] & 0xffc0 == 0xfe80 || host.segments()[0] & 0xff0f == 0xff02 {
                    interface(show, address.u32(24));
                } else {
                    show.number(u64::from(address.u32(24)));
                }
            }
        }
        16 if length >= 12 => {
            show.field("nl_pid");
            show.pid(address.i32(4));
            show.field("nl_groups");
            match address.u32(8) {
                0 => show.put("00000000"),
                groups => show.write(format_args!("{groups:#08x}")),
            }
        }
        17 if length >= 12 => {
            show.field("sll_protocol");
            frame(show, address.u16(2));
            show.field("sll_ifindex");
            interface(show, address.u32(4));
            show.field("sll_hatype");
            show.choice(ARPHRD, u64::from(address.u16(8)), "ARPHRD_???");
            show.field("sll_pkttype");
            const KINDS: Set = &[
                ("PACKET_HOST", 0),
                ("PACKET_BROADCAST", 1),
                ("PACKET_MULTICAST", 2),
                ("PACKET_OTHERHOST", 3),
                ("PACKET_OUTGOING", 4),
                ("PACKET_LOOPBACK", 5),
                ("PACKET_USER", 6),
                ("PACKET_KERNEL", 7),
            ];
            show.choice(KINDS, u64::from(address.u8(10)), "PACKET_???");
            show.field("sll_halen");
            show.number(u64::from(address.u8(11)));
            if address.u8(11) != 0 {
                show.field("sll_addr");
                show.put("[");
                for byte in address.bytes(12, usize::from(address.u8(11))) {
                    show.next();
                    show.hex(u64::from(byte));
                }
                show.put("]");
            }
        }
        31 if length == 10 => {
            show.field("rc_bdaddr");
            // The lowest byte comes first.
            hardware(show, &bytes[2..8]);
            show.field("rc_channel");
            show.number(u64::from(address.u8(8)));
        }
        38 if length >= 88 => {
            show.field("salg_type");
            show.held(&bytes[2..16]);
            show.field("salg_feat");
            show.hex(u64::from(address.u32(16)));
            show.field("salg_mask");
            show.hex(u64::from(address.u32(20)));
            show.field("salg_name");
            show.held(&bytes[24..88]);
        }
        40 if length >= 16 => {
            show.field("svm_cid");
            const HOSTS: Set = &[
                ("VMADDR_CID_HYPERVISOR", 0),
                ("VMADDR_CID_LOCAL", 1),
                ("VMADDR_CID_HOST", 2),
                ("VMADDR_CID_ANY", 0xffff_ffff),
            ];
            show.choice_plain(HOSTS, u64::from(address.u32(8)));
            show.field("svm_port");
            show.hex(u64::from(address.u32(4)));
            show.field("svm_flags");
            show.hex(u64::from(address.u8(12)));
        }
        _ => {
            show.field("sa_data");
            show.quoted(&bytes[2..]);
        }
    }
}
/// The address of connect(2) and bind(2), whose length is the next argument.
pub fn address_in(show: &mut Show<'_>) -> bool {
    show.next();
    let [_, place, length, ..] = show.arguments;
    address(show, place, u64::from(length as u32).min(1 << 30));
    show.next();
    show.signed(i64::from(length as i32));
    true
}

/// An address that the call fills in, and the pointer to its length.
fn address_and_length(show: &mut Show<'_>, place: u64, length: u64) {
    let given = show.given as u32;
    let new = show.get_u32(length);
    match new {
        Some(new) if !show.failed() && show.follow => {
            address(show, place, u64::from(new.min(given)));
            show.next();
            show.put("[");
            if new != given {
                show.write(format_args!("{given} => "));
            }
            show.write(format_args!("{new}]"));
        }
        _ => {
            show.pointer(place);
            show.next();
            if !show.follow || new.is_none() {
                show.pointer(length);
            } else {
                show.write(format_args!("[{given}]"));
            }
        }
    }
}
/// accept(2), getsockname(2), and getpeername(2).
pub fn address_out(show: &mut Show<'_>) -> bool {
    let [_, place, length, flags, ..] = show.arguments;
    if show.outcome.is_none() {
        show.next();
        show.given = show.get_u32(length).map_or(0, u64::from);
        return false;
    }
    address_and_length(show, place, length);
    if crate::names::name(show.number) == Some("accept4") {
        show.next();
        show.flags(SOCK_FLAGS, flags & 0xffff_ffff, "SOCK_???");
    }
    true
}

// Messages.

pub fn send(show: &mut Show<'_>) -> bool {
    let [fd, data, length, flags, place, size] = show.arguments;
    show.next();
    show.netlink = show.is_netlink(fd as i32);
    show.buffer(data, length);
    show.next();
    show.number(length);
    show.next();
    message_flags(show, flags);
    show.next();
    address(show, place, u64::from(size as u32).min(1 << 30));
    show.next();
    show.signed(i64::from(size as i32));
    true
}
pub fn receive(show: &mut Show<'_>) -> bool {
    let [fd, data, length, flags, place, size] = show.arguments;
    if show.outcome.is_none() {
        show.next();
        show.given = show.get_u32(size).map_or(0, u64::from);
        return false;
    }
    if show.failed() {
        show.pointer(data);
    } else {
        show.netlink = show.is_netlink(fd as i32);
        let got = (show.result() as u64).min(length);
        show.buffer(data, got);
    }
    show.next();
    show.number(length);
    show.next();
    message_flags(show, flags);
    show.next();
    address_and_length(show, place, size);
    true
}

/// struct msghdr, and how much of its data there is.
fn header(show: &mut Show<'_>, message: Record<'_>, data: Option<u64>, given: Option<u32>) {
    show.field("msg_name");
    let length = message.u32(8);
    address(show, message.u64(0), u64::from(given.map_or(length, |given| given.min(length))));
    show.field("msg_namelen");
    match given.filter(|&given| given != length) {
        Some(given) => show.write(format_args!("{given} => {length}")),
        None => show.signed(i64::from(length as i32)),
    }
    show.field("msg_iov");
    pieces(show, message.u64(16), message.u64(24), data);
    show.field("msg_iovlen");
    show.number(message.u64(24));
    let length = message.u64(40);
    if length != 0 {
        show.field("msg_control");
        controls(show, message.u64(32), length);
    }
    show.field("msg_controllen");
    show.number(length);
    show.field("msg_flags");
    message_flags(show, u64::from(message.u32(48)));
}

/// The control messages: struct cmsghdr with what follows each.
fn controls(show: &mut Show<'_>, place: u64, length: u64) {
    // No program sends more than a few descriptors or addresses. The kernel's limit is lower than this.
    let mut bytes = vec![0; length.min(1 << 16) as usize];
    if length < 16 || show.read(place, &mut bytes) < bytes.len() {
        return show.pointer(place);
    }
    show.put("[");
    let mut at = 0;
    while bytes.len() - at >= 16 {
        let control = Record(&bytes[at..]);
        let size = control.u64(0);
        show.next();
        show.put("{");
        show.field("cmsg_len");
        show.number(size);
        let (level, kind) = (u64::from(control.u32(8)), u64::from(control.u32(12)));
        show.field("cmsg_level");
        show.choice(SOL, level, "SOL_???");
        show.field("cmsg_type");
        match level {
            0 => show.choice(OPT_IP, kind, "IP_???"),
            1 => show.choice(SCM, kind, "SCM_???"),
            _ => show.hex(kind),
        }
        if size > 16 {
            show.field("cmsg_data");
            let end = (size as usize).min(bytes.len() - at);
            control_data(show, level, kind, &bytes[at + 16..at + end]);
        }
        show.put("}");
        if size < 16 {
            // The list can't go on from here.
            show.put(", ... /* ");
            show.pointer(place.wrapping_add(at as u64 + 16));
            show.put(" */");
            break;
        }
        at = (at as u64).saturating_add(size.saturating_add(7) & !7).min(bytes.len() as u64) as usize;
    }
    show.put("]");
}
fn control_data(show: &mut Show<'_>, level: u64, kind: u64, bytes: &[u8]) {
    let data = Record(bytes);
    match (level, kind) {
        // SCM_RIGHTS.
        (1, 1) => {
            show.put("[");
            for at in 0..bytes.len() / 4 {
                show.next();
                show.fd(data.i32(at * 4));
            }
            show.put("]");
        }
        (1, 2) if bytes.len() >= 12 => {
            show.put("{");
            credentials(show, data, 12);
            show.put("}");
        }
        (1, 29) if bytes.len() >= 16 => show.time_alone(data, "tv_usec"),
        (1, 35) if bytes.len() >= 16 => show.time_alone(data, "tv_nsec"),
        // IP_TTL.
        (0, 2) if bytes.len() >= 4 => show.write(format_args!("[{}]", data.i32(0))),
        // IP_TOS, which is one byte.
        (0, 1) => show.write(format_args!("[{:#x}]", data.u8(0))),
        (0, 8) if bytes.len() >= 12 => {
            show.put("{");
            show.field("ipi_ifindex");
            interface(show, data.u32(0));
            show.field("ipi_spec_dst");
            four(show, data, 4);
            show.field("ipi_addr");
            four(show, data, 8);
            show.put("}");
        }
        _ => show.all_in_hex(bytes),
    }
}
/// struct ucred, or as much of it as there is room for.
fn credentials(show: &mut Show<'_>, data: Record<'_>, length: usize) {
    if length >= 4 {
        show.field("pid");
        show.pid(data.i32(0));
    }
    for (name, at) in [("uid", 4), ("gid", 8)] {
        if length >= at + 4 {
            show.field(name);
            show.id(data.u32(at));
        }
    }
}

const HEADER: usize = 56;
pub fn send_message(show: &mut Show<'_>) -> bool {
    let [fd, place, flags, ..] = show.arguments;
    show.next();
    show.netlink = show.is_netlink(fd as i32);
    show.record::<HEADER>(place, |show, message| header(show, message, Some(u64::MAX), None));
    show.next();
    message_flags(show, flags);
    true
}
pub fn receive_message(show: &mut Show<'_>) -> bool {
    let [fd, place, flags, ..] = show.arguments;
    if show.outcome.is_none() {
        show.next();
        show.given = place.checked_add(8).filter(|_| place != 0).and_then(|at| show.get_u32(at)).map_or(0, u64::from);
        return false;
    }
    if show.failed() {
        show.record::<HEADER>(place, |show, message| {
            show.field("msg_namelen");
            show.signed(i64::from(message.i32(8)));
        });
    } else {
        show.netlink = show.is_netlink(fd as i32);
        let got = show.result() as u64;
        let given = show.given as u32;
        show.record::<HEADER>(place, |show, message| header(show, message, Some(got), Some(given)));
    }
    show.next();
    message_flags(show, flags);
    true
}
/// sendmmsg(2) and recvmmsg(2): struct mmsghdr, with the length that the kernel fills in.
fn messages(show: &mut Show<'_>, count: u64) {
    let place = show.arguments[1];
    let is_done = show.result().max(0) as usize;
    show.array::<64>(place, count, |show, message, index| {
        show.put("{");
        show.field("msg_hdr");
        show.put("{");
        let length = u64::from(message.u32(HEADER));
        let data = if index < is_done { length } else { u64::MAX };
        header(show, message, Some(data), None);
        show.put("}");
        if index < is_done {
            show.field("msg_len");
            show.number(length);
        }
        show.put("}");
    });
}
pub fn send_messages(show: &mut Show<'_>) -> bool {
    let [fd, _, count, flags, ..] = show.arguments;
    if show.outcome.is_none() {
        show.next();
        return false;
    }
    let count = count & 0xffff_ffff;
    show.netlink = show.is_netlink(fd as i32);
    messages(show, count);
    show.next();
    show.number(count);
    show.next();
    message_flags(show, flags);
    true
}
pub fn receive_messages(show: &mut Show<'_>) -> bool {
    let [fd, place, count, flags, time, _] = show.arguments;
    if show.outcome.is_none() {
        show.next();
        show.kept = show.aside(|show| show.timespec(time));
        return false;
    }
    if show.failed() {
        show.pointer(place);
    } else {
        show.netlink = show.is_netlink(fd as i32);
        let got = show.result() as u64;
        messages(show, got);
    }
    show.next();
    show.number(count & 0xffff_ffff);
    show.next();
    message_flags(show, flags);
    show.next();
    let given = std::mem::take(&mut show.kept);
    show.text.extend(given);
    if show.failed() {
        return true;
    }
    if show.result() == 0 {
        show.say(" (Timeout)");
    } else if time != 0 {
        let left = show.aside(|show| show.timespec(time));
        show.say(" (left ");
        show.note.extend(left);
        show.say(")");
    }
    true
}

// Options.

/// The level and the name of an option.
fn option(show: &mut Show<'_>, sets: bool) {
    let [_, level, name, ..] = show.arguments;
    let name = name & 0xffff_ffff;
    show.next();
    show.choice32(SOL, level, "SOL_??");
    show.next();
    // Those of the packet filter share their numbers.
    let tables: Set = match (level as u32, sets) {
        (0, true) => &[("IPT_SO_SET_REPLACE", 64), ("IPT_SO_SET_ADD_COUNTERS", 65)],
        (0, false) => &[
            ("IPT_SO_GET_INFO", 64),
            ("IPT_SO_GET_ENTRIES", 65),
            ("IPT_SO_GET_REVISION_MATCH", 66),
            ("IPT_SO_GET_REVISION_TARGET", 67),
        ],
        (41, true) => &[("IP6T_SO_SET_REPLACE", 64), ("IP6T_SO_SET_ADD_COUNTERS", 65)],
        (41, false) => &[
            ("IP6T_SO_GET_INFO", 64),
            ("IP6T_SO_GET_ENTRIES", 65),
            ("IP6T_SO_GET_REVISION_MATCH", 68),
            ("IP6T_SO_GET_REVISION_TARGET", 69),
        ],
        _ => &[],
    };
    if tables.iter().any(|known| known.1 == name) {
        return show.choice(tables, name, "");
    }
    match level as u32 {
        0 => show.choice(OPT_IP, name, "IP_???"),
        // The filter of a socket is set and asked for with one number.
        1 if sets && name == 26 => show.choice(&[("SO_ATTACH_FILTER", 26)], name, ""),
        1 => show.choice(OPT_SO, name, "SO_???"),
        6 => show.choice(OPT_TCP, name, "TCP_???"),
        17 => show.choice(OPT_UDP, name, "UDP_???"),
        41 => show.choice(OPT_IPV6, name, "IPV6_???"),
        255 => show.choice(&[("ICMP_FILTER", 1)], name, "RAW_???"),
        263 => show.choice(OPT_PACKET, name, "PACKET_???"),
        270 => show.choice(OPT_NETLINK_OPTION, name, "NETLINK_???"),
        279 => show.choice(OPT_ALG, name, "ALG_???"),
        282 => show.choice(OPT_TLS, name, "TLS_???"),
        283 => show.choice(OPT_XDP, name, "XDP_???"),
        _ => show.number(name),
    }
}

/// Whether an option of SOL_SOCKET is one int, whatever length the caller gave.
fn is_int(name: u32) -> bool {
    matches!(name, 1 | 2 | 5..=12 | 14..=16 | 18 | 19 | 27 | 29 | 30 | 32..=37 | 40..=46 | 49 | 53 | 56 | 60 | 63..=65)
        || matches!(name, 68..=70 | 73 | 75 | 76)
}
/// ICMP_FILTER, which has a bit for each type of message that the socket won't get.
fn message_types(show: &mut Show<'_>, set: u32) {
    const TYPES: Set = &[
        ("ICMP_ECHOREPLY", 0),
        ("ICMP_DEST_UNREACH", 3),
        ("ICMP_SOURCE_QUENCH", 4),
        ("ICMP_REDIRECT", 5),
        ("ICMP_ECHO", 8),
        ("ICMP_TIME_EXCEEDED", 11),
        ("ICMP_PARAMETERPROB", 12),
        ("ICMP_TIMESTAMP", 13),
        ("ICMP_TIMESTAMPREPLY", 14),
        ("ICMP_INFO_REQUEST", 15),
        ("ICMP_INFO_REPLY", 16),
        ("ICMP_ADDRESS", 17),
        ("ICMP_ADDRESSREPLY", 18),
    ];
    let is_full = set.count_ones() >= 32 * 2 / 3;
    show.put(if is_full { "~[" } else { "[" });
    let set = if is_full { !set } else { set };
    for (index, kind) in (0..32u64).filter(|kind| set >> kind & 1 != 0).enumerate() {
        if index != 0 {
            show.put(" ");
        }
        show.choice_plain(TYPES, kind);
    }
    show.put("]");
}

/// What an option is set to, or was.
fn value(show: &mut Show<'_>, place: u64, length: u64, sets: bool) {
    let [_, level, name, ..] = show.arguments;
    let (level, name) = (level as u32, name as u32);
    let mut bytes = vec![0; length.min(4096) as usize];
    if place == 0 || !show.follow || show.read(place, &mut bytes) < bytes.len() {
        return show.pointer(place);
    }
    let count = bytes.len();
    let data = Record(&bytes);
    if count < 4 {
        if sets {
            return show.pointer(place);
        }
        return show.data(place, length);
    }
    match (level, name) {
        // SO_LINGER.
        (1, 13) if count >= 8 || !sets => {
            show.write(format_args!("{{l_onoff={}", data.i32(0)));
            if count >= 8 {
                show.write(format_args!(", l_linger={}", data.i32(4)));
            }
            show.put("}");
        }
        (1, 13) => show.pointer(place),
        (1, 17) if !sets => {
            show.put("{");
            credentials(show, data, count);
            show.put("}");
        }
        (1, 4) if !sets => {
            show.put("[");
            match error_name(u64::from(data.u32(0))) {
                Some(name) => show.named(|show| show.number(u64::from(data.u32(0))), |show| show.put(name)),
                None => show.signed(i64::from(data.i32(0))),
            }
            show.put("]");
        }
        // SO_ATTACH_FILTER, which is SO_GET_FILTER too, and SO_ATTACH_REUSEPORT_CBPF.
        (1, 26 | 51) if sets && count >= 16 => filter(show, place),
        (1, 26) => show.pointer(place),
        (1, 51) if sets => show.pointer(place),
        (1, 74) => {
            const STATES: Set = &[("SOCK_TXREHASH_DISABLED", 0), ("SOCK_TXREHASH_ENABLED", 1), ("SOCK_TXREHASH_DEFAULT", 255)];
            show.put("[");
            show.choice(STATES, u64::from(data.u32(0)), "SOCK_TXREHASH_???");
            show.put("]");
        }
        (1, 77) if !sets => {
            show.put("[");
            show.fd(data.i32(0));
            show.put("]");
        }
        (1, _) if is_int(name) => show.write(format_args!("[{}]", data.i32(0))),
        // IP_ADD_MEMBERSHIP and IP_DROP_MEMBERSHIP.
        (0, 35 | 36) if sets && count >= 8 => {
            show.put("{");
            show.field("imr_multiaddr");
            four(show, data, 0);
            show.field("imr_interface");
            four(show, data, 4);
            show.put("}");
        }
        (0, 35 | 36) if sets => show.pointer(place),
        // MCAST_JOIN_GROUP and MCAST_LEAVE_GROUP: struct group_req.
        (0 | 41, 42 | 45) if sets && count >= 136 => {
            show.put("{");
            show.field("gr_interface");
            interface(show, data.u32(0));
            show.field("gr_group");
            show.put("{");
            // Only as much as the family has.
            let length = match data.u16(8) {
                2 => 16,
                10 => 28,
                _ => 128,
            };
            address_of(show, &bytes[8..8 + length]);
            show.put("}}");
        }
        (0 | 41, 42 | 45) if sets => show.pointer(place),
        (0, 51) if count == 4 => {
            let range = data.u32(0);
            show.write(format_args!("[{range:#x}"));
            let end = |port: u32| if port == 0 { String::new() } else { port.to_string() };
            show.write(format_args!(" /* {}..{} */]", end(range & 0xffff), end(range >> 16)));
        }
        (0, 51) => show.quoted_in_hex(&bytes),
        (0, 52) if !sets && count == 4 => {
            show.put("[");
            show.choice(IPPROTO, u64::from(data.u32(0)), "IPPROTO_???");
            show.put("]");
        }
        (0, 52) if !sets => show.quoted_in_hex(&bytes),
        // IPV6_ADD_MEMBERSHIP, IPV6_DROP_MEMBERSHIP, IPV6_JOIN_ANYCAST, and IPV6_LEAVE_ANYCAST.
        (41, 20 | 21 | 27 | 28) if sets && count >= 20 => {
            show.put("{");
            sixteen(show, data, 0, "ipv6mr_multiaddr");
            show.field("ipv6mr_interface");
            interface(show, data.u32(16));
            show.put("}");
        }
        (41, 20 | 21 | 27 | 28) if sets => show.pointer(place),
        (255, 1) => message_types(show, data.u32(0)),
        (263, 6) if !sets => {
            show.write(format_args!("{{tp_packets={}", data.u32(0)));
            if count >= 8 {
                show.write(format_args!(", tp_drops={}", data.u32(4)));
            }
            show.put("}");
        }
        (263, 1 | 2) if sets && count >= 16 => {
            const KINDS: Set = &[
                ("PACKET_MR_MULTICAST", 0),
                ("PACKET_MR_PROMISC", 1),
                ("PACKET_MR_ALLMULTI", 2),
                ("PACKET_MR_UNICAST", 3),
            ];
            show.put("{");
            show.field("mr_ifindex");
            interface(show, data.u32(0));
            show.field("mr_type");
            show.choice(KINDS, u64::from(data.u16(4)), "PACKET_MR_???");
            show.field("mr_alen");
            show.number(u64::from(data.u16(6)));
            show.field("mr_address");
            hardware(show, &data.bytes(8, usize::from(data.u16(6)).min(8)));
            show.put("}");
        }
        (263, 5 | 13) if sets && count >= 16 => {
            show.put("{");
            for (index, name) in ["block_size", "block_nr", "frame_size", "frame_nr"].iter().enumerate() {
                show.field(name);
                show.number(u64::from(data.u32(index * 4)));
            }
            show.put("}");
        }
        (263, 1 | 2 | 5 | 13) if sets => show.pointer(place),
        // NETLINK_LIST_MEMBERSHIPS.
        (270, 9) if !sets => {
            show.put("[");
            for at in 0..count / 4 {
                show.next();
                show.number(u64::from(data.u32(at * 4)));
            }
            show.put("]");
        }
        (270, _) => show.write(format_args!("[{}]", data.i32(0))),
        _ if count == 4 => show.write(format_args!("[{}]", data.i32(0))),
        _ => show.data(place, length),
    }
}
pub fn option_got(show: &mut Show<'_>) -> bool {
    let [_, _, _, place, length, _] = show.arguments;
    if show.outcome.is_none() {
        option(show, false);
        show.next();
        show.given = show.get_u32(length).map_or(0, u64::from);
        return false;
    }
    let given = show.given as u32;
    let new = show.get_u32(length);
    match new {
        Some(new) if !show.failed() && show.follow => {
            if new == 0 {
                show.pointer(place);
            } else {
                value(show, place, u64::from(new), false);
            }
            show.next();
            show.put("[");
            if new != given {
                show.write(format_args!("{given} => "));
            }
            show.write(format_args!("{new}]"));
        }
        Some(_) if show.follow => {
            show.pointer(place);
            show.write(format_args!(", [{given}]"));
        }
        _ => {
            show.pointer(place);
            show.next();
            show.pointer(length);
        }
    }
    true
}
pub fn option_set(show: &mut Show<'_>) -> bool {
    let [_, _, _, place, length, _] = show.arguments;
    option(show, true);
    show.next();
    let size = i64::from(length as i32);
    if size < 0 {
        show.pointer(place);
    } else {
        value(show, place, size as u64, true);
    }
    show.next();
    show.signed(size);
    true
}

// Netlink.

impl Show<'_> {
    /// Data of a socket, or of any other descriptor: the messages of netlink have their headers shown.
    pub fn buffer(&mut self, place: u64, length: u64) {
        let Some(protocol) = self.netlink.filter(|_| self.follow) else {
            return self.data(place, length);
        };
        let mut bytes = vec![0; length.min(1 << 20) as usize];
        if place == 0 || self.read(place, &mut bytes) < bytes.len() {
            return self.pointer(place);
        }
        self.netlink_messages(&bytes, protocol);
    }

    fn netlink_messages(&mut self, bytes: &[u8], protocol: Netlink) {
        if bytes.len() < 16 {
            return self.quoted_in_hex(bytes);
        }
        let mut messages = Vec::new();
        let mut rest = bytes;
        while rest.len() >= 16 {
            let length = Record(rest).u32(0) as usize;
            messages.push(&rest[..length.clamp(16, rest.len())]);
            if length < 16 {
                break;
            }
            rest = rest.get(length.next_multiple_of(4)..).unwrap_or_default();
            if (1..16).contains(&rest.len()) {
                messages.push(rest);
            }
        }
        if let [message] = messages[..] {
            return self.netlink_message(message, protocol, 0);
        }
        self.put("[");
        for (index, message) in messages.iter().enumerate() {
            self.next();
            if index >= self.config.length && self.short {
                self.put("...");
                break;
            }
            if message.len() < 16 {
                self.quoted_in_hex(message);
            } else {
                self.netlink_message(message, protocol, 0);
            }
        }
        self.put("]");
    }

    /// struct nlmsghdr, and what follows it. An error holds the message that it is about, which is an error itself only
    /// where a program writes nonsense, so `depth` ends that.
    fn netlink_message(&mut self, bytes: &[u8], protocol: Netlink, depth: u32) {
        const DEEPEST: u32 = 32;
        const DONE: u16 = 3;
        const ERROR: u16 = 2;
        const ROUTE: u64 = 0;
        const SOCKETS: u64 = 4;
        const FIREWALL: u64 = 12;
        const GENERIC: u64 = 16;
        let message = Record(bytes);
        let kind = message.u16(4);
        let body = &bytes[16..];
        if !body.is_empty() {
            self.put("[");
        }
        self.put("{");
        self.field("nlmsg_len");
        self.number(u64::from(message.u32(0)));
        self.field("nlmsg_type");
        let is_route = protocol.0 == Some(ROUTE) && kind >= 16;
        let is_generic = protocol.0 == Some(GENERIC) && kind >= 16;
        let is_firewall = protocol.0 == Some(FIREWALL) && kind >= 16;
        let is_socket = protocol.0 == Some(SOCKETS) && kind >= 16;
        let (kinds, unknown) = match protocol.0 {
            _ if kind < 16 => (NLMSG, "NLMSG_???"),
            Some(ROUTE) => (RTM, "RTM_???"),
            Some(SOCKETS) => (SOCK_DIAG, "SOCK_DIAG_???"),
            Some(6) => (XFRM_MSG, "XFRM_MSG_???"),
            Some(9) => (AUDIT, "AUDIT_???"),
            _ => (NLMSG, "NLMSG_???"),
        };
        if is_generic {
            match self.generic_family(kind) {
                Some(name) => self.named(|show| show.hex(u64::from(kind)), |show| show.put(&name)),
                None => self.unknown(u64::from(kind), "GENERIC_FAMILY_???"),
            }
        } else if is_firewall {
            super::netlink::firewall_kind(self, kind);
        } else {
            self.choice(kinds, u64::from(kind), unknown);
        }
        self.field("nlmsg_flags");
        const CAPPED: Set = &[("NLM_F_CAPPED", 0x100), ("NLM_F_ACK_TLVS", 0x200)];
        // What the upper flags say depends on what the message asks for.
        let more: Set = match kind {
            ERROR => CAPPED,
            _ if matches!(protocol.0, Some(4 | 16)) && kind >= 16 => NLM_GET,
            // XFRM_MSG_GETSA and XFRM_MSG_GETPOLICY.
            18 | 21 if protocol.0 == Some(6) => NLM_GET,
            _ if is_firewall => [NLM_NEW, NLM_DEL, NLM_GET, &[]][super::netlink::firewall_does(kind)],
            _ if !is_route => &[],
            _ => [NLM_NEW, NLM_DEL, NLM_GET, &[]][usize::from(kind & 3)],
        };
        let flags = u64::from(message.u16(6));
        self.kinds(flags, |show, flags| {
            let start = show.text.len();
            let rest = show.add_flags(NLM_F, flags, true);
            let rest = show.add_flags(more, rest, show.text.len() == start);
            if rest != 0 || flags == 0 {
                if show.text.len() != start {
                    show.put("|");
                }
                show.hex(rest);
            }
        });
        self.field("nlmsg_seq");
        self.number(u64::from(message.u32(8)));
        self.field("nlmsg_pid");
        self.signed(i64::from(message.i32(12)));
        self.put("}");
        if body.is_empty() {
            return;
        }
        self.put(", ");
        let content = Record(body);
        match kind {
            DONE if body.len() == 4 => self.signed(i64::from(content.i32(0))),
            ERROR if body.len() >= 20 && depth < DEEPEST => {
                // The kernel says how long the message was, and may leave its content out.
                let is_capped = flags & 0x100 != 0;
                let length = if is_capped { 16 } else { (content.u32(4) as usize).clamp(16, body.len() - 4) };
                let more = body.get(4 + length.next_multiple_of(4)..).filter(|more| !more.is_empty());
                if more.is_some() {
                    self.put("[");
                }
                self.put("{");
                self.field("error");
                let error = i64::from(content.i32(0));
                match error_name(error.unsigned_abs()).filter(|_| error < 0) {
                    Some(name) => self.named(
                        |show| show.signed(error),
                        |show| {
                            show.put("-");
                            show.put(name);
                        },
                    ),
                    None => self.signed(error),
                }
                self.field("msg");
                self.netlink_message(&body[4..4 + length], protocol, depth + 1);
                self.put("}");
                if let Some(more) = more {
                    self.put(", ");
                    super::netlink::error(self, more);
                    self.put("]");
                }
            }
            _ if is_route && (super::route::body(self, kind, body) || super::netlink::route(self, kind, body)) => {}
            _ if is_route => super::netlink::plain_body(self, body),
            _ if is_socket => super::netlink::socket(self, kind, flags & 1 != 0, body),
            _ if is_generic => super::netlink::generic(self, kind, body),
            _ if is_firewall => super::netlink::firewall(self, body),
            _ => self.quoted_in_hex(body),
        }
        self.put("]");
    }
}
