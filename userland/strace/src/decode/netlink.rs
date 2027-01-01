//! What netlink messages say about sockets (sock_diag(7)), rules, queues, namespaces, and the generic families, and the
//! headers of those of the firewall. The names are those of the kernel's headers for programs, and a value that is not
//! known here is hexadecimal.
use super::route::{after, attributes, device, host, number, numbers, plain, protocol, small, text};
use super::sockets::{four, in_order, interface, port, sixteen};
use crate::show::{Record, Show};
use bu_calls::*;

/// A header that is cut off shows only its family.
fn cut(show: &mut Show<'_>, name: &str, family: u8) {
    show.put("{");
    show.field(name);
    show.choice(AF, u64::from(family), "AF_???");
    show.rest();
    show.put("}");
}
/// A message of a kind that is not known here: its family, and the rest as bytes.
pub fn plain_body(show: &mut Show<'_>, bytes: &[u8]) {
    show.put("{");
    show.field("family");
    show.choice(AF, u64::from(bytes[0]), "AF_???");
    if bytes.len() > 1 {
        show.field("data");
        show.quoted_in_hex(&bytes[1..]);
    }
    show.put("}");
}
fn more(show: &mut Show<'_>, bytes: &[u8], size: usize, family: u8, set: Set, unknown: &str, value: super::route::Value) {
    if bytes.len() > size {
        show.put(", ");
        attributes(show, &bytes[size..], family, set, unknown, value);
    }
}
fn counted(show: &mut Show<'_>, name: &str, value: u64) {
    show.field(name);
    show.number(value);
}
/// The words of a structure, each with its name.
fn words(show: &mut Show<'_>, part: Record<'_>, at: usize, names: &[&str]) {
    for (index, name) in names.iter().enumerate() {
        counted(show, name, u64::from(part.u32(at + index * 4)));
    }
}
fn cookie(show: &mut Show<'_>, name: &str, part: Record<'_>, at: usize) {
    show.field(name);
    show.put("[");
    show.number(u64::from(part.u32(at)));
    show.put(", ");
    show.number(u64::from(part.u32(at + 4)));
    show.put("]");
}
/// Bits that stand for the numbers of a set, from `first` on.
fn bits(show: &mut Show<'_>, set: Set, value: u64, first: u64, around: (&str, &str)) {
    if value == 0 {
        return show.put("0");
    }
    show.kinds(value, |show, value| {
        let mut rest = value;
        for &(name, number) in set.iter().filter(|known| known.1 >= first) {
            let bit = 1 << (number - first);
            if rest & bit != 0 {
                show.write(format_args!("{}1<<{}{name}{}", if rest == value { "" } else { "|" }, around.0, around.1));
                rest &= !bit;
            }
        }
        if rest == value {
            show.unknown(value, if around.0.is_empty() { "1<<TCP_???" } else { "1<<(INET_DIAG_???-1)" });
        } else if rest != 0 {
            show.put("|");
            show.hex(rest);
        }
    });
}
fn state(show: &mut Show<'_>, name: &str, value: u8) {
    show.field(name);
    show.choice(TCP_STATE, u64::from(value), "TCP_???");
}
fn states(show: &mut Show<'_>, name: &str, value: u32) {
    show.field(name);
    bits(show, TCP_STATE, u64::from(value), 0, ("", ""));
}
fn extensions(show: &mut Show<'_>, value: u8) {
    show.field("idiag_ext");
    bits(show, INET_DIAG, u64::from(value), 1, ("(", "-1)"));
}

/// What the kernel says about an error, after the message that it is about.
pub fn error(show: &mut Show<'_>, bytes: &[u8]) {
    attributes(show, bytes, 0, NLMSGERR_ATTR, "NLMSGERR_ATTR_???", |show, name, data, _| match name {
        "NLMSGERR_ATTR_MSG" => text(show, data),
        "NLMSGERR_ATTR_OFFS" => plain(show, data, 4),
        "NLMSGERR_ATTR_COOKIE" => row(show, data, 1, |show, one| show.number(u64::from(one.u8(0)))),
        _ => show.quoted_in_hex(data),
    });
}

// Sockets.

/// struct inet_diag_sockid, of 48 bytes.
fn socket_id(show: &mut Show<'_>, family: u8, part: Record<'_>, at: usize) {
    show.field("id");
    show.put("{");
    show.field("idiag_sport");
    port(show, part, at);
    show.field("idiag_dport");
    port(show, part, at + 2);
    for (name, at) in [("idiag_src", at + 4), ("idiag_dst", at + 20)] {
        if family == 10 {
            show.next();
            sixteen(show, part, at, name);
        } else {
            show.field(name);
            four(show, part, at);
        }
    }
    show.field("idiag_if");
    interface(show, part.u32(at + 36));
    cookie(show, "idiag_cookie", part, at + 40);
    show.put("}");
}

/// A question to sock_diag(7), or an answer.
pub fn socket(show: &mut Show<'_>, kind: u16, is_question: bool, bytes: &[u8]) {
    const BY_FAMILY: u16 = 20;
    let family = bytes[0];
    if bytes.len() < 2 || !matches!(family, 1 | 2 | 10 | 16 | 17) {
        return plain_body(show, bytes);
    }
    match (family, is_question) {
        (2 | 10, true) if kind < BY_FAMILY => old_question(show, family, bytes),
        (2 | 10, true) => inet_question(show, family, bytes),
        (2 | 10, false) => inet_answer(show, family, bytes),
        (_, true) => question(show, family, bytes),
        (1, false) => unix_answer(show, family, bytes),
        (16, false) => netlink_answer(show, family, bytes),
        _ => packet_answer(show, family, bytes),
    }
}
/// The start of a question, unless it is shorter than `size`.
fn begin(show: &mut Show<'_>, name: &str, family: u8, bytes: &[u8], size: usize) -> bool {
    if bytes.len() < size {
        cut(show, name, family);
        return false;
    }
    show.put("{");
    show.field(name);
    show.choice(AF, u64::from(family), "AF_???");
    true
}
fn inet_question(show: &mut Show<'_>, family: u8, bytes: &[u8]) {
    if !begin(show, "sdiag_family", family, bytes, 56) {
        return;
    }
    let part = Record(bytes);
    show.field("sdiag_protocol");
    show.choice(IPPROTO, u64::from(part.u8(1)), "IPPROTO_???");
    extensions(show, part.u8(2));
    states(show, "idiag_states", part.u32(4));
    socket_id(show, family, part, 8);
    show.put("}");
    more(show, bytes, 56, family, INET_DIAG_REQ, "INET_DIAG_REQ_???", asked);
}
fn old_question(show: &mut Show<'_>, family: u8, bytes: &[u8]) {
    if !begin(show, "idiag_family", family, bytes, 60) {
        return;
    }
    let part = Record(bytes);
    counted(show, "idiag_src_len", u64::from(part.u8(1)));
    counted(show, "idiag_dst_len", u64::from(part.u8(2)));
    extensions(show, part.u8(3));
    socket_id(show, family, part, 4);
    states(show, "idiag_states", part.u32(52));
    counted(show, "idiag_dbs", u64::from(part.u32(56)));
    show.put("}");
    more(show, bytes, 60, family, INET_DIAG_REQ, "INET_DIAG_REQ_???", asked);
}
fn asked(show: &mut Show<'_>, name: &str, data: &[u8], _: u8) {
    match name {
        "INET_DIAG_REQ_BYTECODE" if data.len() >= 4 => {
            filter_step(show, Record(data));
            if data.len() > 4 {
                show.put(", ");
                compared(show, data[0], &data[4..]);
            }
        }
        "INET_DIAG_REQ_PROTOCOL" => protocol(show, data),
        _ => show.quoted_in_hex(data),
    }
}
/// struct inet_diag_bc_op: what is asked about a socket, and how far to go on when that is so, and when not.
fn filter_step(show: &mut Show<'_>, step: Record<'_>) {
    show.put("{");
    show.field("code");
    show.choice(INET_DIAG_BC, u64::from(step.u8(0)), "INET_DIAG_BC_???");
    counted(show, "yes", u64::from(step.u8(1)));
    counted(show, "no", u64::from(step.u16(2)));
    show.put("}");
}
/// What the first step of a filter compares with: a port, which is in a step of its own, an address, an interface, or a mark.
fn compared(show: &mut Show<'_>, code: u8, bytes: &[u8]) {
    let part = Record(bytes);
    match code {
        2..=5 if bytes.len() >= 4 => filter_step(show, part),
        7 | 8 if bytes.len() >= 8 => {
            let (family, address) = (bytes[0], &bytes[8..]);
            show.put("{");
            show.field("family");
            show.choice(AF, u64::from(family), "AF_???");
            counted(show, "prefix_len", u64::from(bytes[1]));
            counted(show, "port", u64::from(part.u32(4)));
            match family {
                0 => {}
                10 if address.len() >= 16 => {
                    show.next();
                    sixteen(show, part, 8, "addr");
                }
                _ if address.is_empty() => {}
                _ => {
                    show.field("addr");
                    host(show, address, family);
                }
            }
            show.put("}");
        }
        9 => device(show, bytes),
        10 if bytes.len() >= 8 => numbers(show, bytes, &["mark", "mask"], 4),
        _ => show.quoted_in_hex(bytes),
    }
}
fn question(show: &mut Show<'_>, family: u8, bytes: &[u8]) {
    let size = if family == 1 { 24 } else { 20 };
    if !begin(show, "sdiag_family", family, bytes, size) {
        return;
    }
    let part = Record(bytes);
    let what = u64::from(part.u8(1));
    show.field("sdiag_protocol");
    match family {
        1 => {
            show.number(what);
            states(show, "udiag_states", part.u32(4));
            counted(show, "udiag_ino", u64::from(part.u32(8)));
            show.field("udiag_show");
            show.flags(UDIAG_SHOW, u64::from(part.u32(12)), "UDIAG_SHOW_???");
            cookie(show, "udiag_cookie", part, 16);
        }
        16 => {
            const ALL: Set = &[("NDIAG_PROTO_ALL", 255)];
            show.choice(if what == 255 { ALL } else { NETLINK }, what, "NETLINK_???");
            counted(show, "ndiag_ino", u64::from(part.u32(4)));
            show.field("ndiag_show");
            show.flags(NDIAG_SHOW, u64::from(part.u32(8)), "NDIAG_SHOW_???");
            cookie(show, "ndiag_cookie", part, 12);
        }
        _ => {
            show.hex(what);
            counted(show, "pdiag_ino", u64::from(part.u32(4)));
            show.field("pdiag_show");
            show.flags(PACKET_SHOW, u64::from(part.u32(8)), "PACKET_SHOW_???");
            cookie(show, "pdiag_cookie", part, 12);
        }
    }
    show.put("}");
}

fn inet_answer(show: &mut Show<'_>, family: u8, bytes: &[u8]) {
    if !begin(show, "idiag_family", family, bytes, 72) {
        return;
    }
    let part = Record(bytes);
    state(show, "idiag_state", part.u8(1));
    counted(show, "idiag_timer", u64::from(part.u8(2)));
    counted(show, "idiag_retrans", u64::from(part.u8(3)));
    socket_id(show, family, part, 4);
    words(show, part, 52, &["idiag_expires", "idiag_rqueue", "idiag_wqueue", "idiag_uid", "idiag_inode"]);
    show.put("}");
    more(show, bytes, 72, family, INET_DIAG, "INET_DIAG_???", |show, name, data, family| match name {
        "INET_DIAG_MEMINFO" => numbers(show, data, &["idiag_rmem", "idiag_wmem", "idiag_fmem", "idiag_tmem"], 4),
        "INET_DIAG_VEGASINFO" => numbers(show, data, &["tcpv_enabled", "tcpv_rttcnt", "tcpv_rtt", "tcpv_minrtt"], 4),
        "INET_DIAG_CONG" => text(show, data),
        "INET_DIAG_TOS" | "INET_DIAG_TCLASS" | "INET_DIAG_SKV6ONLY" => plain(show, data, 1),
        "INET_DIAG_SKMEMINFO" => memory(show, data),
        "INET_DIAG_SHUTDOWN" => match small(data) {
            None => show.quoted_in_hex(data),
            Some(0) => show.put("0"),
            Some(value) => {
                show.hex(value);
                show.put(" /* ");
                show.with_names(|show| show.flags(SHUTDOWN, value, "???_SHUTDOWN"));
                show.put(" */");
            }
        },
        "INET_DIAG_DCTCPINFO" if data.len() >= 16 => {
            let part = Record(data);
            show.put("{");
            counted(show, "dctcp_enabled", u64::from(part.u16(0)));
            counted(show, "dctcp_ce_state", u64::from(part.u16(2)));
            words(show, part, 4, &["dctcp_alpha", "dctcp_ab_ecn", "dctcp_ab_tot"]);
            show.put("}");
        }
        "INET_DIAG_BBRINFO" if data.len() >= 20 => {
            let part = Record(data);
            show.put("{");
            for (name, at) in [("bbr_bw_lo", 0), ("bbr_bw_hi", 4)] {
                show.field(name);
                show.hex(u64::from(part.u32(at)));
            }
            words(show, part, 8, &["bbr_min_rtt", "bbr_pacing_gain", "bbr_cwnd_gain"]);
            show.put("}");
        }
        "INET_DIAG_PROTOCOL" => protocol(show, data),
        "INET_DIAG_MARK" | "INET_DIAG_CLASS_ID" => plain(show, data, 4),
        "INET_DIAG_CGROUP_ID" => plain(show, data, 8),
        "INET_DIAG_ULP_INFO" => attributes(show, data, family, INET_ULP_INFO, "INET_ULP_INFO_???", |show, name, data, _| match name {
            "INET_ULP_INFO_NAME" => text(show, data),
            _ => show.quoted_in_hex(data),
        }),
        "INET_DIAG_SK_BPF_STORAGES" => {
            attributes(show, data, family, SK_DIAG_BPF_STORAGE_REP, "SK_DIAG_BPF_STORAGE_???", |show, name, data, family| match name {
                "SK_DIAG_BPF_STORAGE" => {
                    attributes(show, data, family, SK_DIAG_BPF_STORAGE, "SK_DIAG_BPF_STORAGE_???", |show, name, data, _| match (name, data.len()) {
                        ("SK_DIAG_BPF_STORAGE_MAP_ID", _) => plain(show, data, 4),
                        ("SK_DIAG_BPF_STORAGE_MAP_VALUE", 1 | 2 | 4 | 8) => show.hex(small(data).unwrap_or(0)),
                        _ => show.quoted_in_hex(data),
                    });
                }
                _ => show.quoted_in_hex(data),
            });
        }
        "INET_DIAG_SOCKOPT" if data.len() >= 2 => {
            const BITS: [&str; 11] = [
                "recverr", "is_icsk", "freebind", "hdrincl", "mc_loop", "transparent", "mc_all", "nodefrag",
                "bind_address_no_port", "recverr_rfc4884", "defer_connect",
            ];
            show.put("{");
            let value = u64::from(Record(data).u8(0)) | u64::from(Record(data).u8(1)) << 8;
            for (bit, name) in BITS.iter().enumerate() {
                counted(show, name, value >> bit & 1);
            }
            show.field("unused");
            show.hex(value >> 11);
            show.put(" /* bits 3..8 */}");
        }
        _ => show.quoted_in_hex(data),
    });
}
/// How much memory a socket has: numbers, each at the place that says which it is.
fn memory(show: &mut Show<'_>, data: &[u8]) {
    if data.len() < 4 {
        return show.quoted_in_hex(data);
    }
    show.put("[");
    for (index, value) in data.chunks_exact(4).enumerate() {
        show.next();
        if show.short && index == show.config.length {
            show.put("...");
            break;
        }
        show.put("[");
        show.choice_in_tens(SK_MEMINFO, index as u64, "SK_MEMINFO_???");
        show.put("]=");
        show.number(u64::from(Record(value).u32(0)));
    }
    show.put("]");
}
/// Numbers of the same size, in brackets.
fn row(show: &mut Show<'_>, data: &[u8], size: usize, mut one: impl FnMut(&mut Show<'_>, Record<'_>)) {
    if data.len() < size {
        return show.quoted_in_hex(data);
    }
    show.put("[");
    for (index, value) in data.chunks_exact(size).enumerate() {
        if index != 0 {
            show.put(", ");
        }
        if show.short && index == show.config.length {
            show.put("...");
            break;
        }
        one(show, Record(value));
    }
    show.put("]");
}

fn unix_answer(show: &mut Show<'_>, family: u8, bytes: &[u8]) {
    if !begin(show, "udiag_family", family, bytes, 16) {
        return;
    }
    let part = Record(bytes);
    show.field("udiag_type");
    show.choice(SOCK, u64::from(part.u8(1)), "SOCK_???");
    state(show, "udiag_state", part.u8(2));
    counted(show, "udiag_ino", u64::from(part.u32(4)));
    cookie(show, "udiag_cookie", part, 8);
    show.put("}");
    more(show, bytes, 16, family, UNIX_DIAG, "UNIX_DIAG_???", |show, name, data, _| match name {
        "UNIX_DIAG_NAME" => text(show, data),
        "UNIX_DIAG_VFS" if data.len() >= 8 => {
            let place = u64::from(Record(data).u32(4));
            show.put("{");
            show.field("udiag_vfs_dev");
            // The kernel's own form of a device: 12 bits, and then 20.
            show.makedev(place >> 20, place & 0xf_ffff);
            counted(show, "udiag_vfs_ino", u64::from(Record(data).u32(0)));
            show.put("}");
        }
        "UNIX_DIAG_PEER" | "UNIX_DIAG_UID" => plain(show, data, 4),
        "UNIX_DIAG_ICONS" => row(show, data, 4, |show, one| show.number(u64::from(one.u32(0)))),
        "UNIX_DIAG_RQLEN" => numbers(show, data, &["udiag_rqueue", "udiag_wqueue"], 4),
        "UNIX_DIAG_MEMINFO" => memory(show, data),
        "UNIX_DIAG_SHUTDOWN" => plain(show, data, 1),
        _ => show.quoted_in_hex(data),
    });
}
fn netlink_answer(show: &mut Show<'_>, family: u8, bytes: &[u8]) {
    if !begin(show, "ndiag_family", family, bytes, 28) {
        return;
    }
    let part = Record(bytes);
    show.field("ndiag_type");
    show.choice(SOCK, u64::from(part.u8(1)), "SOCK_???");
    show.field("ndiag_protocol");
    show.choice(NETLINK, u64::from(part.u8(2)), "NETLINK_???");
    state(show, "ndiag_state", part.u8(3));
    words(show, part, 4, &["ndiag_portid", "ndiag_dst_portid", "ndiag_dst_group", "ndiag_ino"]);
    cookie(show, "ndiag_cookie", part, 20);
    show.put("}");
    more(show, bytes, 28, family, NETLINK_DIAG, "NETLINK_DIAG_???", |show, name, data, _| match name {
        "NETLINK_DIAG_MEMINFO" => memory(show, data),
        "NETLINK_DIAG_GROUPS" => row(show, data, 8, |show, one| show.write(format_args!("{:#016x}", one.u64(0)))),
        "NETLINK_DIAG_RX_RING" | "NETLINK_DIAG_TX_RING" => {
            numbers(show, data, &["ndr_block_size", "ndr_block_nr", "ndr_frame_size", "ndr_frame_nr"], 4);
        }
        "NETLINK_DIAG_FLAGS" => flags(show, data, NDIAG_FLAG, "NDIAG_FLAG_???"),
        _ => show.quoted_in_hex(data),
    });
}
fn flags(show: &mut Show<'_>, data: &[u8], set: Set, unknown: &str) {
    match data.len() {
        4..=8 => show.flags(set, u64::from(Record(data).u32(0)), unknown),
        _ => show.quoted_in_hex(data),
    }
}
fn packet_answer(show: &mut Show<'_>, family: u8, bytes: &[u8]) {
    if !begin(show, "pdiag_family", family, bytes, 16) {
        return;
    }
    let part = Record(bytes);
    show.field("pdiag_type");
    show.choice(SOCK, u64::from(part.u8(1)), "SOCK_???");
    show.field("pdiag_num");
    show.choice(ETH_P, u64::from(part.u16(2)), "ETH_P_???");
    counted(show, "pdiag_ino", u64::from(part.u32(4)));
    cookie(show, "pdiag_cookie", part, 8);
    show.put("}");
    more(show, bytes, 16, family, PACKET_DIAG, "PACKET_DIAG_???", |show, name, data, _| match name {
        "PACKET_DIAG_INFO" if data.len() >= 24 => {
            let part = Record(data);
            show.put("{");
            show.field("pdi_index");
            interface(show, part.u32(0));
            show.field("pdi_version");
            show.choice(TPACKET, u64::from(part.u32(4)), "TPACKET_???");
            words(show, part, 8, &["pdi_reserve", "pdi_copy_thresh", "pdi_tstamp"]);
            show.field("pdi_flags");
            show.flags(PDI, u64::from(part.u32(20)), "PDI_???");
            show.put("}");
        }
        "PACKET_DIAG_MCLIST" => row(show, data, 44, |show, one| {
            show.put("{");
            show.field("pdmc_index");
            interface(show, one.u32(0));
            counted(show, "pdmc_count", u64::from(one.u32(4)));
            counted(show, "pdmc_type", u64::from(one.u16(8)));
            counted(show, "pdmc_alen", u64::from(one.u16(10)));
            show.field("pdmc_addr");
            let address = one.bytes(12, usize::from(one.u16(10)).min(32));
            show.all_in_hex(&address);
            show.put("}");
        }),
        "PACKET_DIAG_RX_RING" | "PACKET_DIAG_TX_RING" => {
            const RING: &[&str] = &[
                "pdr_block_size", "pdr_block_nr", "pdr_frame_size", "pdr_frame_nr", "pdr_retire_tmo", "pdr_sizeof_priv",
                "pdr_features",
            ];
            numbers(show, data, RING, 4);
        }
        "PACKET_DIAG_FANOUT" | "PACKET_DIAG_UID" => plain(show, data, 4),
        "PACKET_DIAG_MEMINFO" => memory(show, data),
        "PACKET_DIAG_FILTER" => row(show, data, 8, super::process::instruction),
        _ => show.quoted_in_hex(data),
    });
}

// The rest of NETLINK_ROUTE.

/// What follows the header of a message about rules, queues, namespaces, settings, tables of neighbors, labels, and
/// next hops, if its kind is one of them.
pub fn route(show: &mut Show<'_>, kind: u16, bytes: &[u8]) -> bool {
    let family = bytes[0];
    let part = Record(bytes);
    match kind {
        // RTM_NEWRULE and those that follow.
        32..=34 => {
            if !begin(show, "family", family, bytes, 12) {
                return true;
            }
            counted(show, "dst_len", u64::from(part.u8(1)));
            counted(show, "src_len", u64::from(part.u8(2)));
            show.field("tos");
            show.flags(IPTOS, u64::from(part.u8(3)), "IPTOS_TOS_???");
            show.field("table");
            show.choice(RT_TABLE, u64::from(part.u8(4)), "RT_TABLE_???");
            show.field("action");
            show.choice(FR_ACT, u64::from(part.u8(7)), "FR_ACT_???");
            show.field("flags");
            show.flags(FIB_RULE, u64::from(part.u32(8)), "FIB_RULE_???");
            show.put("}");
            more(show, bytes, 12, family, FRA, "FRA_???", rule);
        }
        // RTM_NEWQDISC, RTM_NEWTCLASS, RTM_NEWTFILTER, RTM_NEWCHAIN, and those that follow each.
        36..=38 | 40..=42 | 44..=46 | 100..=102 => {
            if !begin(show, "tcm_family", family, bytes, 20) {
                return true;
            }
            show.field("tcm_ifindex");
            interface(show, part.u32(4));
            words(show, part, 8, &["tcm_handle", "tcm_parent", "tcm_info"]);
            show.put("}");
            more(show, bytes, 20, family, TCA, "TCA_???", queue);
        }
        48..=50 => alone(show, "tca_family", bytes, TCA_ROOT, "TCA_ROOT_???", action),
        64 | 66 | 67 => alone(show, "ndtm_family", bytes, NDTA, "NDTA_???", neighbors),
        72..=74 => {
            if !begin(show, "ifal_family", family, bytes, 12) {
                return true;
            }
            counted(show, "ifal_prefixlen", u64::from(part.u8(2)));
            counted(show, "ifal_flags", u64::from(part.u8(3)));
            show.field("ifal_index");
            interface(show, part.u32(4));
            counted(show, "ifal_seq", u64::from(part.u32(8)));
            show.put("}");
            more(show, bytes, 12, family, IFAL, "IFAL_???", |show, name, data, family| match name {
                "IFAL_ADDRESS" => host(show, data, family),
                "IFAL_LABEL" => plain(show, data, 4),
                _ => show.quoted_in_hex(data),
            });
        }
        80..=82 => alone(show, "ncm_family", bytes, NETCONFA, "NETCONFA_???", |show, name, data, _| match name {
            "NETCONFA_IFINDEX" => device(show, data),
            "" | "NETCONFA_UNSPEC" => show.quoted_in_hex(data),
            _ => plain(show, data, 4),
        }),
        88..=90 => alone(show, "rtgen_family", bytes, NETNSA, "NETNSA_???", |show, name, data, _| match name {
            "" | "NETNSA_NONE" => show.quoted_in_hex(data),
            _ => {
                if let Some(value) = number(show, data, 4) {
                    show.signed(i64::from(value as i32));
                }
            }
        }),
        104..=106 => {
            if !begin(show, "nh_family", family, bytes, 8) {
                return true;
            }
            show.field("nh_scope");
            show.choice(RT_SCOPE, u64::from(part.u8(1)), "RT_SCOPE_???");
            show.field("nh_protocol");
            show.choice(RTPROT, u64::from(part.u8(2)), "RTPROT_???");
            show.field("nh_flags");
            show.flags(RTNH_FLAG, u64::from(part.u32(4)), "RTNH_F_???");
            show.put("}");
            more(show, bytes, 8, family, NHA, "NHA_???", hop);
        }
        _ => return false,
    }
    true
}
/// A header with nothing but the family, which attributes follow after four bytes.
fn alone(show: &mut Show<'_>, name: &str, bytes: &[u8], set: Set, unknown: &str, value: super::route::Value) {
    show.put("{");
    show.field(name);
    show.choice(AF, u64::from(bytes[0]), "AF_???");
    show.put("}");
    more(show, bytes, 4, bytes[0], set, unknown, value);
}
fn rule(show: &mut Show<'_>, name: &str, data: &[u8], family: u8) {
    match name {
        "FRA_DST" | "FRA_SRC" => host(show, data, family),
        "FRA_IIFNAME" | "FRA_OIFNAME" => text(show, data),
        "FRA_GOTO" | "FRA_PRIORITY" | "FRA_FWMARK" | "FRA_FLOW" | "FRA_SUPPRESS_IFGROUP" | "FRA_SUPPRESS_PREFIXLEN"
        | "FRA_FWMASK" => plain(show, data, 4),
        "FRA_TUN_ID" if data.len() >= 8 => in_order(show, &data[..8], |show| {
            show.write(format_args!("htobe64({})", u64::from_be(Record(data).u64(0))));
        }),
        "FRA_TABLE" => {
            if let Some(table) = number(show, data, 4) {
                show.choice(RT_TABLE, table, "");
            }
        }
        "FRA_L3MDEV" | "FRA_DSCP" => plain(show, data, 1),
        "FRA_UID_RANGE" => numbers(show, data, &["start", "end"], 4),
        "FRA_PROTOCOL" => {
            if let Some(protocol) = number(show, data, 1) {
                show.choice(RTPROT, protocol, "RTPROT_???");
            }
        }
        "FRA_IP_PROTO" => protocol(show, data),
        "FRA_SPORT_RANGE" | "FRA_DPORT_RANGE" if data.len() >= 4 => {
            show.put("{");
            counted(show, "start", u64::from(Record(data).u16(0)));
            counted(show, "end", u64::from(Record(data).u16(2)));
            show.put("}");
        }
        _ => show.quoted_in_hex(data),
    }
}
fn queue(show: &mut Show<'_>, name: &str, data: &[u8], family: u8) {
    match name {
        "TCA_KIND" | "TCA_EXT_WARN_MSG" => text(show, data),
        "TCA_STATS" if data.len() >= 36 => {
            let part = Record(data);
            show.put("{");
            counted(show, "bytes", part.u64(0));
            words(show, part, 8, &["packets", "drops", "overlimits", "bps", "pps", "qlen", "backlog"]);
            show.put("}");
        }
        "TCA_RATE" if data.len() >= 2 => {
            show.put("{");
            show.field("interval");
            show.signed(i64::from(Record(data).u8(0) as i8));
            counted(show, "ewma_log", u64::from(Record(data).u8(1)));
            show.put("}");
        }
        "TCA_FCNT" | "TCA_CHAIN" | "TCA_INGRESS_BLOCK" | "TCA_EGRESS_BLOCK" | "TCA_DUMP_FLAGS" => plain(show, data, 4),
        "TCA_HW_OFFLOAD" => plain(show, data, 1),
        "TCA_STATS2" => attributes(show, data, family, TCA_STATS, "TCA_STATS_???", measured),
        "TCA_STAB" => attributes(show, data, family, TCA_STAB, "TCA_STAB_???", |show, name, data, _| match name {
            "TCA_STAB_BASE" if data.len() >= 24 => {
                let part = Record(data);
                show.put("{");
                counted(show, "cell_log", u64::from(part.u8(0)));
                counted(show, "size_log", u64::from(part.u8(1)));
                show.field("cell_align");
                show.signed(i64::from(part.i16(2)));
                show.field("overhead");
                show.signed(i64::from(part.i32(4)));
                words(show, part, 8, &["linklayer", "mpu", "mtu", "tsize"]);
                show.put("}");
            }
            "TCA_STAB_DATA" => row(show, data, 2, |show, one| show.number(u64::from(one.u16(0)))),
            _ => show.quoted_in_hex(data),
        }),
        _ => show.quoted_in_hex(data),
    }
}
fn measured(show: &mut Show<'_>, name: &str, data: &[u8], _: u8) {
    match name {
        "TCA_STATS_BASIC" | "TCA_STATS_BASIC_HW" if data.len() >= 12 => {
            show.put("{");
            counted(show, "bytes", Record(data).u64(0));
            counted(show, "packets", u64::from(Record(data).u32(8)));
            show.put("}");
        }
        "TCA_STATS_RATE_EST" => numbers(show, data, &["bps", "pps"], 4),
        "TCA_STATS_QUEUE" => numbers(show, data, &["qlen", "backlog", "drops", "requeues", "overlimits"], 4),
        "TCA_STATS_RATE_EST64" => numbers(show, data, &["bps", "pps"], 8),
        "TCA_STATS_PKT64" => plain(show, data, 8),
        _ => show.quoted_in_hex(data),
    }
}
fn action(show: &mut Show<'_>, name: &str, data: &[u8], family: u8) {
    match name {
        "TCA_ROOT_TAB" => attributes(show, data, family, &[], "", |show, _, data, family| {
            attributes(show, data, family, TCA_ACT, "TCA_ACT_???", |show, name, data, family| match name {
                "TCA_ACT_KIND" => text(show, data),
                "TCA_ACT_INDEX" | "TCA_ACT_IN_HW_COUNT" => plain(show, data, 4),
                "TCA_ACT_STATS" => attributes(show, data, family, TCA_STATS, "TCA_STATS_???", measured),
                "TCA_ACT_FLAGS" => flags(show, data, TCA_ACT_FLAGS, "TCA_ACT_FLAGS_???"),
                "TCA_ACT_HW_STATS" | "TCA_ACT_USED_HW_STATS" => flags(show, data, TCA_ACT_HW_STATS, "TCA_ACT_HW_STATS_???"),
                _ => show.quoted_in_hex(data),
            });
        }),
        "TCA_ROOT_FLAGS" => flags(show, data, TCA_ACT_FLAG, "TCA_ACT_FLAG_???"),
        "TCA_ROOT_COUNT" => plain(show, data, 4),
        "TCA_ROOT_TIME_DELTA" => match small(data) {
            Some(value) => show.write(format_args!("{value} /* {}.{:03} s */", value / 1000, value % 1000)),
            None => show.quoted_in_hex(data),
        },
        "TCA_ROOT_EXT_WARN_MSG" => text(show, data),
        _ => show.quoted_in_hex(data),
    }
}
fn neighbors(show: &mut Show<'_>, name: &str, data: &[u8], family: u8) {
    match name {
        "NDTA_NAME" => text(show, data),
        "NDTA_THRESH1" | "NDTA_THRESH2" | "NDTA_THRESH3" => plain(show, data, 4),
        "NDTA_CONFIG" if data.len() >= 32 => {
            let part = Record(data);
            show.put("{");
            counted(show, "ndtc_key_len", u64::from(part.u16(0)));
            counted(show, "ndtc_entry_size", u64::from(part.u16(2)));
            words(show, part, 4, &["ndtc_entries", "ndtc_last_flush", "ndtc_last_rand", "ndtc_hash_rnd"]);
            show.field("ndtc_hash_mask");
            show.write(format_args!("{:#08x}", part.u32(20)));
            words(show, part, 24, &["ndtc_hash_chain_gc", "ndtc_proxy_qlen"]);
            show.put("}");
        }
        "NDTA_PARMS" => attributes(show, data, family, NDTPA, "NDTPA_???", |show, name, data, _| match name {
            "NDTPA_IFINDEX" => device(show, data),
            "NDTPA_REFCNT" | "NDTPA_QUEUE_LEN" | "NDTPA_APP_PROBES" | "NDTPA_UCAST_PROBES" | "NDTPA_MCAST_PROBES"
            | "NDTPA_PROXY_QLEN" | "NDTPA_QUEUE_LENBYTES" | "NDTPA_MCAST_REPROBES" => plain(show, data, 4),
            "" | "NDTPA_UNSPEC" | "NDTPA_PAD" => show.quoted_in_hex(data),
            _ => plain(show, data, 8),
        }),
        "NDTA_STATS" => {
            const STATS: &[&str] = &[
                "ndts_allocs", "ndts_destroys", "ndts_hash_grows", "ndts_res_failed", "ndts_lookups", "ndts_hits",
                "ndts_rcv_probes_mcast", "ndts_rcv_probes_ucast", "ndts_periodic_gc_runs", "ndts_forced_gc_runs",
                "ndts_table_fulls",
            ];
            numbers(show, data, STATS, 8);
        }
        "NDTA_GC_INTERVAL" => plain(show, data, 8),
        _ => show.quoted_in_hex(data),
    }
}
fn hop(show: &mut Show<'_>, name: &str, data: &[u8], family: u8) {
    match name {
        "NHA_ID" | "NHA_BLACKHOLE" | "NHA_GROUPS" | "NHA_FDB" => plain(show, data, 4),
        "NHA_GROUP" => row(show, data, 8, |show, one| {
            show.put("{");
            counted(show, "id", u64::from(one.u32(0)));
            counted(show, "weight", u64::from(one.u8(4)));
            counted(show, "weight_high", u64::from(one.u8(5)));
            show.put("}");
        }),
        "NHA_GROUP_TYPE" => match data.len() {
            2..=8 => show.choice(NEXTHOP_GRP_TYPE, u64::from(Record(data).u16(0)), "NEXTHOP_GRP_TYPE_???"),
            _ => show.quoted_in_hex(data),
        },
        "NHA_RES_GROUP" => attributes(show, data, family, NHA_RES_GROUP, "NHA_RES_GROUP_???", bucket),
        "NHA_RES_BUCKET" => attributes(show, data, family, NHA_RES_BUCKET, "NHA_RES_BUCKET_???", bucket),
        "NHA_OIF" | "NHA_MASTER" => device(show, data),
        "NHA_GATEWAY" => host(show, data, family),
        "NHA_ENCAP_TYPE" => {
            if let Some(kind) = number(show, data, 2) {
                show.choice(LWTUNNEL_ENCAP, kind, "LWTUNNEL_ENCAP_???");
            }
        }
        _ => show.quoted_in_hex(data),
    }
}

fn bucket(show: &mut Show<'_>, name: &str, data: &[u8], _: u8) {
    match name {
        "NHA_RES_GROUP_BUCKETS" | "NHA_RES_BUCKET_INDEX" => plain(show, data, 2),
        "NHA_RES_BUCKET_NH_ID" => plain(show, data, 4),
        "" | "NHA_RES_GROUP_PAD" | "NHA_RES_BUCKET_PAD" => show.quoted_in_hex(data),
        // Times in hundredths of a second.
        _ => match small(data) {
            Some(time) => show.write(format_args!("{time} /* {}.{:02} s */", time / 100, time % 100)),
            None => show.quoted_in_hex(data),
        },
    }
}

// Generic netlink.

/// The number of the family that tells about all the others.
pub const CONTROL: u16 = 16;

/// A message of a generic family. Only those of the first one, nlctrl, have names for what is in them.
pub fn generic(show: &mut Show<'_>, kind: u16, bytes: &[u8]) {
    if bytes.len() < 4 {
        return show.quoted_in_hex(bytes);
    }
    let part = Record(bytes);
    let command = u64::from(part.u8(0));
    show.put("{");
    show.field("cmd");
    if kind == CONTROL {
        show.choice(CTRL_CMD, command, "CTRL_CMD_???");
    } else {
        show.hex(command);
    }
    counted(show, "version", u64::from(part.u8(1)));
    if part.u16(2) != 0 {
        show.field("reserved");
        show.hex(u64::from(part.u16(2)));
    }
    show.put("}");
    if kind != CONTROL {
        return more(show, bytes, 4, 0, &[], "", |show, _, data, _| show.quoted_in_hex(data));
    }
    // The commands of a family have the names of nlctrl's only where the message is about that one.
    let is_own = family_told(&bytes[4..]).is_none_or(|family| family == CONTROL);
    more(show, bytes, 4, u8::from(is_own), CTRL_ATTR, "CTRL_ATTR_???", control);
}
fn family_told(mut rest: &[u8]) -> Option<u16> {
    const FAMILY_ID: u16 = 1;
    while rest.len() >= 6 {
        if Record(rest).u16(2) == FAMILY_ID {
            return Some(Record(rest).u16(4));
        }
        match after(rest) {
            0 => break,
            next => rest = &rest[next..],
        }
    }
    None
}
fn control(show: &mut Show<'_>, name: &str, data: &[u8], own: u8) {
    match name {
        "CTRL_ATTR_FAMILY_ID" => {
            if let Some(family) = number(show, data, 2) {
                show.hex(family);
            }
        }
        "CTRL_ATTR_FAMILY_NAME" => text(show, data),
        "CTRL_ATTR_VERSION" | "CTRL_ATTR_HDRSIZE" | "CTRL_ATTR_MAXATTR" | "CTRL_ATTR_OP" => plain(show, data, 4),
        "CTRL_ATTR_OPS" => attributes(show, data, own, &[], "", |show, _, data, own| {
            attributes(show, data, own, CTRL_ATTR_OP, "CTRL_ATTR_OP_???", |show, name, data, own| match name {
                "CTRL_ATTR_OP_ID" if own == 0 && data.len() >= 4 => show.hex(u64::from(Record(data).u32(0))),
                "CTRL_ATTR_OP_ID" => flagless(show, data, CTRL_CMD, "CTRL_CMD_???"),
                "CTRL_ATTR_OP_FLAGS" => flags(show, data, GENL, "GENL_???"),
                _ => show.quoted_in_hex(data),
            });
        }),
        "CTRL_ATTR_MCAST_GROUPS" => attributes(show, data, 0, &[], "", |show, _, data, _| {
            attributes(show, data, 0, CTRL_ATTR_MCAST_GRP, "CTRL_ATTR_MCAST_GRP_???", |show, name, data, _| match name {
                "CTRL_ATTR_MCAST_GRP_NAME" => text(show, data),
                "CTRL_ATTR_MCAST_GRP_ID" => {
                    if let Some(group) = number(show, data, 4) {
                        show.hex(group);
                    }
                }
                _ => show.quoted_in_hex(data),
            });
        }),
        "CTRL_ATTR_POLICY" => attributes(show, data, 0, &[], "", |show, _, data, _| {
            attributes(show, data, 0, &[], "", |show, _, data, _| {
                attributes(show, data, 0, NL_POLICY_TYPE_ATTR, "NL_POLICY_TYPE_ATTR_???", policy);
            });
        }),
        "CTRL_ATTR_OP_POLICY" => attributes(show, data, 0, &[], "", |show, _, data, _| {
            attributes(show, data, 0, CTRL_ATTR_POLICY, "CTRL_ATTR_POLICY_???", |show, name, data, _| match name {
                "CTRL_ATTR_POLICY_DO" | "CTRL_ATTR_POLICY_DUMP" => plain(show, data, 4),
                _ => show.quoted_in_hex(data),
            });
        }),
        _ => show.quoted_in_hex(data),
    }
}

/// One of a set in 4 bytes, for which up to 8 are taken.
fn flagless(show: &mut Show<'_>, data: &[u8], set: Set, unknown: &str) {
    match data.len() {
        4..=8 => show.choice(set, u64::from(Record(data).u32(0)), unknown),
        _ => show.quoted_in_hex(data),
    }
}
/// What a family takes as an attribute.
fn policy(show: &mut Show<'_>, name: &str, data: &[u8], _: u8) {
    let hex = |show: &mut Show<'_>, size| {
        if let Some(value) = number(show, data, size) {
            show.hex(value);
        }
    };
    match name {
        "NL_POLICY_TYPE_ATTR_TYPE" => flagless(show, data, NL_ATTR_TYPE, "NL_ATTR_TYPE_???"),
        "NL_POLICY_TYPE_ATTR_MIN_VALUE_S" | "NL_POLICY_TYPE_ATTR_MAX_VALUE_S" => {
            if let Some(value) = number(show, data, 8) {
                show.signed(value as i64);
            }
        }
        "NL_POLICY_TYPE_ATTR_MIN_VALUE_U" | "NL_POLICY_TYPE_ATTR_MAX_VALUE_U" => plain(show, data, 8),
        "NL_POLICY_TYPE_ATTR_MIN_LENGTH" | "NL_POLICY_TYPE_ATTR_MAX_LENGTH" => plain(show, data, 4),
        "NL_POLICY_TYPE_ATTR_POLICY_IDX" | "NL_POLICY_TYPE_ATTR_POLICY_MAXTYPE"
        | "NL_POLICY_TYPE_ATTR_BITFIELD32_MASK" => hex(show, 4),
        "NL_POLICY_TYPE_ATTR_MASK" => hex(show, 8),
        _ => show.quoted_in_hex(data),
    }
}

// The firewall.

/// The names of the messages of a part of the firewall, and what stands for one without a name.
fn firewall_messages(part: u64) -> (Set, &'static str) {
    match part {
        1 => (IPCTNL_MSG_CT, "IPCTNL_MSG_CT_???"),
        2 => (IPCTNL_MSG_EXP, "IPCTNL_MSG_EXP_???"),
        3 => (NFQNL_MSG, "NFQNL_MSG_???"),
        4 => (NFULNL_MSG, "NFULNL_MSG_???"),
        5 => (OSF_MSG, "OSF_MSG_???"),
        6 => (IPSET_CMD, "IPSET_CMD_???"),
        7 => (NFNL_MSG_ACCT, "NFNL_MSG_ACCT_???"),
        8 => (IPCTNL_MSG_TIMEOUT, "IPCTNL_MSG_TIMEOUT_???"),
        9 => (NFNL_MSG_CTHELPER, "NFNL_MSG_CTHELPER_???"),
        10 => (NFT_MSG, "NFT_MSG_???"),
        11 => (NFNL_MSG_COMPAT, "NFNL_MSG_COMPAT_???"),
        12 => (NFNL_MSG_HOOK, "NFT_MSG_HOOK_???"),
        _ => (&[], ""),
    }
}
/// The kind of a message to or from the firewall: a part of it, and what that is to do.
pub fn firewall_kind(show: &mut Show<'_>, kind: u16) {
    if let 16 | 17 = kind {
        return show.choice(NFNL_MSG_BATCH, u64::from(kind), "");
    }
    let (part, message) = (u64::from(kind >> 8), u64::from(kind & 0xff));
    show.kinds(u64::from(kind), |show, _| {
        show.choice(NFNL_SUBSYS, part, "NFNL_SUBSYS_???");
        show.put("<<8|");
        let (known, unknown) = firewall_messages(part);
        show.choice(known, message, unknown);
    });
}
/// Whether such a message makes something (0), deletes it (1), asks for it (2), or does something else (3).
pub fn firewall_does(kind: u16) -> usize {
    let message = u64::from(kind & 0xff);
    let known = firewall_messages(u64::from(kind >> 8)).0.iter().find(|known| known.1 == message);
    let word = |word: &str| known.is_some_and(|known| known.0.contains(word));
    if kind < 0x100 { 3 } else if word("_NEW") { 0 } else if word("_DEL") || word("_DESTROY") { 1 } else if word("_GET") { 2 } else { 3 }
}
pub fn firewall(show: &mut Show<'_>, bytes: &[u8]) {
    if bytes.len() < 4 {
        return show.quoted_in_hex(bytes);
    }
    const VERSION: Set = &[("NFNETLINK_V0", 0)];
    show.put("{");
    show.field("nfgen_family");
    show.choice(AF, u64::from(bytes[0]), "AF_???");
    show.field("version");
    show.choice(VERSION, u64::from(bytes[1]), "NFNETLINK_???");
    show.field("res_id");
    port(show, Record(bytes), 2);
    show.put("}");
    more(show, bytes, 4, 0, &[], "", |show, _, data, _| show.quoted_in_hex(data));
}
