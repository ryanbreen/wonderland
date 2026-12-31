//! What -details prints for a tunnel over IPv4 or IPv6: ip-link(8). Attribute
//! numbers and flags are those of the kernel's published if_tunnel.h and
//! ip6_tunnel.h.
use crate::kinds::{put, tos_shown};
use crate::out::{Fields, Json, Row};
use crate::Ip;
use bu_netcfg::kernel::Attrs;
use bu_netcfg::Result;

/// The attributes that every kind has under its own numbers, or 0 for none.
#[derive(Clone, Copy)]
pub struct Numbers {
    /// Whether the tunnel runs over IPv6.
    pub six: bool,
    pub link: u16,
    pub local: u16,
    pub remote: u16,
    pub keys: [u16; 2],
    pub mark: u16,
    pub ttl: u16,
    pub limit: u16,
    pub flow: u16,
    pub flags: u16,
    pub external: u16,
    /// The type, the flags, and the two ports of FOU or GUE.
    pub encap: [u16; 4],
}
const GRE: Numbers = Numbers {
    six: false,
    link: 1,
    local: 6,
    remote: 7,
    keys: [4, 5],
    mark: 20,
    ttl: 8,
    limit: 11,
    flow: 12,
    flags: 13,
    external: 18,
    encap: [14, 15, 16, 17],
};
const IP: Numbers = Numbers {
    six: false,
    link: 1,
    local: 2,
    remote: 3,
    keys: [0, 0],
    mark: 20,
    ttl: 4,
    limit: 6,
    flow: 7,
    flags: 8,
    external: 19,
    encap: [15, 16, 17, 18],
};
const VTI: Numbers = Numbers {
    six: false,
    link: 1,
    local: 4,
    remote: 5,
    keys: [2, 3],
    mark: 6,
    ttl: 0,
    limit: 0,
    flow: 0,
    flags: 0,
    external: 0,
    encap: [0; 4],
};
/// IP6_TNL_F_*.
pub const NO_LIMIT: u32 = 1;
pub const INNER_CLASS: u32 = 2;
pub const INNER_LABEL: u32 = 4;
pub const TAKE_DSCP: u32 = 0x10;
pub const INNER_MARK: u32 = 0x20;
pub const LOCAL_REMOTE: u32 = 0x40;

/// The attributes of a kind of tunnel, or nothing for another link.
pub fn numbers(kind: &[u8]) -> Option<Numbers> {
    let base = match kind {
        b"gre" | b"gretap" | b"erspan" | b"ip6gre" | b"ip6gretap" | b"ip6erspan" => GRE,
        b"ipip" | b"sit" | b"ip6tnl" => IP,
        b"vti" | b"vti6" => VTI,
        _ => return None,
    };
    let six = kind.starts_with(b"ip6") || kind == b"vti6";
    Some(Numbers { six, ..base })
}

/// The settings of a tunnel of this kind, or nothing if it is of another.
pub fn shown(ip: &mut Ip, row: &mut Row, kind: &[u8], a: &Attrs) -> Result<Option<Fields>> {
    let Some(n) = numbers(kind) else {
        return Ok(None);
    };
    let (gre, six) = (n.limit == GRE.limit, n.six);
    let mut json = vec![];
    if a.get(n.external).is_some() {
        put(row, &mut json, "external", "external", true)
    }
    if n.ttl == IP.ttl {
        let name = match (a.u8(9), six) {
            (Some(0), _) => Some("any"),
            (Some(4), false) => Some("ipip"),
            (Some(4), true) => Some("ipip6"),
            (Some(41), false) => Some("ip6ip"),
            (Some(41), true) => Some("ip6ip6"),
            (Some(137), false) => Some("mplsip"),
            _ => None,
        };
        if let Some(name) = name {
            put(row, &mut json, "proto", name, name)
        }
    }
    for (attr, name) in [(n.remote, "remote"), (n.local, "local")] {
        let text = end(ip, &n, a.get(attr));
        let line = [name.as_bytes(), b" ", &text].concat();
        row.text(line);
        row.text(" ");
        json.push((name, text.into()))
    }
    if let Some(link) = a.u32(n.link).filter(|&link| link != 0) {
        let name = ip.link_name(link)?;
        row.text([b"dev ", &name[..], b" "].concat());
        json.push(("link", name.into()))
    }
    if n.ttl != 0 {
        let ttl = a.u8(n.ttl).unwrap_or(0);
        let word = if six { "hoplimit" } else { "ttl" };
        let text = match ttl {
            0 => format!("{word} inherit"),
            _ => format!("{word} {ttl}"),
        };
        put(row, &mut json, "ttl", &text, u32::from(ttl));
        if six {
            class(row, &mut json, &n, a)
        } else {
            tos_shown(row, &mut json, a.u8(if gre { 9 } else { 5 }));
        }
    }
    match a.u8(10).map(|on| on != 0) {
        // GRE says nothing where it finds the path's MTU, as is usual.
        Some(true) if gre && !six => json.push(("pmtudisc", true.into())),
        Some(on) if n.ttl != 0 && !six => {
            let text = if on { "pmtudisc" } else { "nopmtudisc" };
            put(row, &mut json, "pmtudisc", text, on)
        }
        None if !gre && n.ttl != 0 && !six => put(row, &mut json, "pmtudisc", "nopmtudisc", false),
        _ => {}
    }
    if gre {
        if !six && a.u8(19).is_some_and(|on| on != 0) {
            put(row, &mut json, "ignore_df", "ignore-df", true)
        }
        let flags = |attr| {
            a.get(attr)
                .and_then(|b| b.try_into().ok())
                .map_or(0, u16::from_be_bytes)
        };
        let (into, out) = (flags(2), flags(3));
        keys(
            row,
            &mut json,
            &n,
            a,
            [into & 0x2000 != 0, out & 0x2000 != 0],
        );
        for (on, name) in [
            (into & 0x1000, "iseq"),
            (out & 0x1000, "oseq"),
            (into & 0x8000, "icsum"),
            (out & 0x8000, "ocsum"),
        ] {
            if on != 0 {
                put(row, &mut json, name, name, true)
            }
        }
    } else {
        keys(row, &mut json, &n, a, [true; 2])
    }
    if n.ttl == IP.ttl && !six {
        if flag_bits(a, n.flags) & 1 != 0 {
            put(row, &mut json, "isatap", "isatap", true)
        }
        rapid(row, &mut json, a)
    }
    let flags = if six { flag_bits(a, n.flags) } else { 0 };
    if gre && flags & LOCAL_REMOTE != 0 {
        local_remote(row, &mut json)
    }
    if flags & INNER_MARK != 0 {
        put(
            row,
            &mut json,
            "ip6_tnl_f_use_orig_fwmark",
            "fwmark inherit",
            true,
        )
    } else if let Some(mark) = a.u32(n.mark).filter(|&mark| mark != 0) {
        let mark = format!("{mark:#x}");
        put(row, &mut json, "fwmark", &format!("fwmark {mark}"), mark)
    }
    if gre {
        mirrored(row, &mut json, a)
    }
    if n.ttl != 0 {
        around(row, &mut json, &n, a)
    }
    Ok(Some(json))
}

/// The address at one end, which any other host may have when it is zero.
fn end(ip: &Ip, n: &Numbers, value: Option<&[u8]>) -> Vec<u8> {
    match value.filter(|b| b.iter().any(|&b| b != 0)) {
        Some(b) if b.len() == if n.six { 16 } else { 4 } => ip.address_text(b),
        Some(_) => b"unknown".into(),
        None => b"any".into(),
    }
}
/// A tunnel's flags. They have two bytes over IPv4, and four over IPv6.
pub fn flag_bits(a: &Attrs, attr: u16) -> u32 {
    a.u32(attr)
        .or_else(|| a.u16(attr).map(u32::from))
        .unwrap_or(0)
}
fn local_remote(row: &mut Row, json: &mut Fields) {
    put(
        row,
        json,
        "ip6_tnl_f_allow_local_remote",
        "allow-localremote",
        true,
    )
}
/// The fields of an IPv6 header, and what they take from the packet inside.
fn class(row: &mut Row, json: &mut Fields, n: &Numbers, a: &Attrs) {
    let flags = flag_bits(a, n.flags);
    if flags & NO_LIMIT != 0 {
        put(
            row,
            json,
            "ip6_tnl_f_ign_encap_limit",
            "encaplimit none",
            true,
        )
    } else if let Some(limit) = a.u8(n.limit) {
        put(
            row,
            json,
            "encap_limit",
            &format!("encaplimit {limit}"),
            u32::from(limit),
        )
    }
    let flow = a
        .get(n.flow)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_be_bytes);
    if flags & INNER_CLASS != 0 {
        put(
            row,
            json,
            "ip6_tnl_f_use_orig_tclass",
            "tclass inherit",
            true,
        )
    } else if let Some(flow) = flow {
        let class = format!("0x{:02x}", flow >> 20 & 0xff);
        put(row, json, "tclass", &format!("tclass {class}"), class)
    }
    if flags & INNER_LABEL != 0 {
        put(
            row,
            json,
            "ip6_tnl_f_use_orig_flowlabel",
            "flowlabel inherit",
            true,
        )
    } else if let Some(flow) = flow {
        let label = format!("0x{:05x}", flow & 0xfffff);
        put(row, json, "flowlabel", &format!("flowlabel {label}"), label)
    }
    if flags & TAKE_DSCP != 0 {
        put(row, json, "ip6_tnl_f_rcv_dscp_copy", "dscp inherit", true)
    }
    if n.limit == IP.limit {
        if flags & 8 != 0 {
            put(row, json, "ip6_tnl_f_mip6_dev", "mip6", true)
        }
        if flags & LOCAL_REMOTE != 0 {
            local_remote(row, json)
        }
    }
}
/// The keys of the packets that come in and go out, written like IPv4
/// addresses.
fn keys(row: &mut Row, json: &mut Fields, n: &Numbers, a: &Attrs, used: [bool; 2]) {
    for ((attr, name), used) in n.keys.into_iter().zip(["ikey", "okey"]).zip(used) {
        let key = a.get(attr).filter(|_| used && attr != 0);
        let key = key.and_then(|b| <[u8; 4]>::try_from(b).ok());
        // vti has a key whenever it is not zero.
        if let Some(key) = key.filter(|&key| n.ttl != 0 || key != [0; 4]) {
            let key = std::net::Ipv4Addr::from(key).to_string();
            put(row, json, name, &format!("{name} {key}"), key)
        }
    }
}
/// IPv6 rapid deployment (RFC 5969): the prefix of the site, and that of the
/// relays.
fn rapid(row: &mut Row, json: &mut Fields, a: &Attrs) {
    let network = |prefix: u16, length: u16| {
        let length = a.u16(length).filter(|&n| n != 0)?;
        let address = a.get(prefix).and_then(crate::args::address)?;
        Some((
            bu_inet::presentation(address).to_string(),
            u32::from(length),
        ))
    };
    let Some((prefix, length)) = network(11, 13) else {
        return;
    };
    row.text(format!("6rd-prefix {prefix}/{length} "));
    json.extend([("prefix", prefix.into()), ("prefixlen", length.into())]);
    if let Some((prefix, length)) = network(12, 14) {
        row.text(format!("6rd-relay_prefix {prefix}/{length} "));
        json.extend([
            ("relay_prefix", prefix.into()),
            ("relay_prefixlen", length.into()),
        ])
    }
}
/// How ERSPAN marks what it mirrors.
fn mirrored(row: &mut Row, json: &mut Fields, a: &Attrs) {
    if let Some(index) = a.u32(21) {
        put(
            row,
            json,
            "erspan_index",
            &format!("erspan_index {index}"),
            index,
        )
    }
    if let Some(version) = a.u8(22) {
        let text = format!("erspan_ver {version}");
        put(row, json, "erspan_ver", &text, u32::from(version))
    }
    if let Some(direction) = a.u8(23) {
        let name = if direction == 0 { "ingress" } else { "egress" };
        put(row, json, "erspan_dir", &format!("erspan_dir {name}"), name)
    }
    if let Some(id) = a.u16(24) {
        let id = if id == 0 {
            "0".into()
        } else {
            format!("{id:#x}")
        };
        put(row, json, "erspan_hwid", &format!("erspan_hwid {id}"), id)
    }
}
/// The UDP header of FOU or GUE around the tunnel's packets.
fn around(row: &mut Row, json: &mut Fields, n: &Numbers, a: &Attrs) {
    let [kind, flags, source, target] = n.encap;
    let Some(kind) = a.u16(kind).filter(|&kind| kind != 0) else {
        return;
    };
    let name = match kind {
        1 => Some("fou"),
        2 => Some("gue"),
        _ => None,
    };
    let port = |attr| crate::kinds::port_number(a.get(attr).unwrap_or_default());
    let (from, to) = (port(source), port(target));
    let mut inside: Fields = vec![("type", name.map_or(Json::Null, Json::from))];
    row.text(format!("encap {} ", name.unwrap_or("unknown")));
    let shown = if from == 0 {
        "auto".into()
    } else {
        from.to_string()
    };
    put(
        row,
        &mut inside,
        "sport",
        &format!("encap-sport {shown}"),
        from,
    );
    put(row, &mut inside, "dport", &format!("encap-dport {to}"), to);
    let flags = a.u16(flags).unwrap_or(0);
    for (bit, name) in ["csum", "csum6", "remcsum"].into_iter().enumerate() {
        let on = flags >> bit & 1 != 0;
        let no = if on { "" } else { "no" };
        put(row, &mut inside, name, &format!("{no}encap-{name}"), on)
    }
    json.push(("encap", Json::Object(inside)))
}
