//! What a route or a next hop puts around a packet: the lightweight tunnels
//! of ip-route(8). Attribute numbers are those of the kernel's uapi headers
//! linux/lwtunnel.h, linux/mpls_iptunnel.h, linux/seg6_iptunnel.h,
//! linux/seg6_local.h, linux/ioam6_iptunnel.h, and linux/ila.h.
use crate::args::*;
use crate::kinds::wide;
use crate::names::Set;
use crate::out::Row;
use crate::{help, Ip, Json};
use bu_netcfg::kernel::{word, Attrs, Request};
use bu_netcfg::Result;
use std::io;

/// Kinds by number, from 1.
const KINDS: [&str; 10] = [
    "mpls",
    "ip",
    "ila",
    "ip6",
    "seg6",
    "bpf",
    "seg6local",
    "rpl",
    "ioam6",
    "xfrm",
];
/// Parts of a GRE header (RFC 2890) that a packet carries.
const FLAGS: [(u16, &str); 3] = [(4, "key"), (1, "csum"), (8, "seq")];
/// The same place in both kinds of ip: its number, and its word in each.
const IP_OPTIONS: u16 = 8;
/// How a packet gets its segments (RFC 8986, section 5, and RFC 8754).
const MODES: [&str; 5] = ["inline", "encap", "l2encap", "encap.red", "l2encap.red"];
/// What a node does with a segment that is its own (RFC 8986, section 4).
const ACTIONS: [&str; 16] = [
    "End",
    "End.X",
    "End.T",
    "End.DX2",
    "End.DX6",
    "End.DX4",
    "End.DT6",
    "End.DT4",
    "End.B6",
    "End.B6.Encaps",
    "End.BM",
    "End.S",
    "End.AS",
    "End.AM",
    "End.BPF",
    "End.DT46",
];
/// How the End actions vary, each by the bit of its number, from 1.
const FLAVORS: [&str; 4] = ["psp", "usp", "usd", "next-csid"];
const CHECKSUMS: [&str; 4] = [
    "adj-transport",
    "neutral-map",
    "no-action",
    "neutral-map-auto",
];
const IDENTIFIERS: [&str; 6] = [
    "iid",
    "luid",
    "virt-v4",
    "virt-uni-v6",
    "virt-multi-v6",
    "nonlocal-addr",
];
const HOOKS: [&str; 2] = ["output", "input"];

/// Settings in the making. Each may be given once.
struct Settings {
    attrs: Request,
    seen: Vec<u16>,
}
impl Settings {
    fn put(&mut self, attr: u16, option: &str, word: &[u8], data: &[u8]) -> Result<()> {
        self.once(attr, option, word)?;
        self.attrs.attr(attr, data);
        Ok(())
    }
    fn once(&mut self, attr: u16, option: &str, word: &[u8]) -> Result<()> {
        if self.seen.contains(&attr) {
            return Err(garbage(option, word));
        }
        self.seen.push(attr);
        Ok(())
    }
}
fn bad(word: &[u8], option: &str) -> io::Error {
    wrong(word, &format!("\"{option}\" value is invalid\n"))
}
fn byte(word: &[u8], option: &str) -> Result<u8> {
    let n = number(word).and_then(|n| u8::try_from(n).ok());
    n.ok_or_else(|| bad(word, option))
}
/// The place of a word in a list.
fn place(list: &[&str], word: &[u8]) -> Option<usize> {
    list.iter().position(|w| w.as_bytes() == word)
}
/// A segment routing header (RFC 8754, section 2): the last segment comes first.
/// `room` leaves a place for the address that the packet had.
fn segments(list: &[u8], hmac: Option<u32>, room: bool) -> Result<Vec<u8>> {
    const ROUTING: u8 = 4;
    const HMAC: u8 = 5;
    const HAS_HMAC: u8 = 8;
    let mut stack = vec![[0; 16].into(); room.into()];
    for word in list.split(|&b| b == b',') {
        stack.insert(usize::from(room), Prefix::address(word, INET6)?.bytes);
    }
    let last = u8::try_from(stack.len() - 1);
    let mut rest = stack.concat();
    if let Some(key) = hmac {
        rest.extend([HMAC, 38, 0, 0]);
        rest.extend(key.to_be_bytes());
        rest.extend([0; 32])
    }
    let length = u8::try_from(rest.len() / 8).ok().zip(last.ok());
    let (length, last) = length.ok_or_else(|| say(&[b"ip: too many segments"], 1))?;
    let flags = if hmac.is_some() { HAS_HMAC } else { 0 };
    let mut header = vec![0, length, ROUTING, last, last, flags, 0, 0];
    header.extend(rest);
    Ok(header)
}
/// `CLASS:TYPE:DATA[,...]`, `GBP`, or `VERSION:INDEX:DIRECTION:ID`: what the header
/// of a geneve, a vxlan, or an erspan link carries.
fn tunnel_options(key: &str, word: &[u8]) -> Option<Vec<u8>> {
    let mut r = Request::new(0, 0, &[]);
    let parts = |list: &'_ [u8], n| -> Option<Vec<Vec<u8>>> {
        let list: Vec<_> = list.split(|&b| b == b':').map(<[u8]>::to_vec).collect();
        (list.len() == n).then_some(list)
    };
    let small = |word: &[u8]| u8::try_from(number(word)?).ok();
    match key {
        "geneve_opts" => {
            for option in word.split(|&b| b == b',') {
                let p = parts(option, 3)?;
                let class = u16::try_from(number(&p[0])?).ok()?;
                let kind = small(&p[1])?;
                let data = p[2].chunks(2).map(|c| u8::try_from(digits(c, 16)?).ok());
                let data = data.collect::<Option<Vec<u8>>>()?;
                if p[2].is_empty() || p[2].len() % 8 != 0 {
                    return None;
                }
                r.nest(1, true, |r| {
                    r.attr(1, &class.to_be_bytes())
                        .attr(2, &[kind])
                        .attr(3, &data);
                });
            }
        }
        "vxlan_opts" => {
            let policy = number(word)?;
            r.nest(2, true, |r| {
                r.u32(1, policy);
            });
        }
        _ => {
            let p = parts(word, 4)?;
            let (version, index) = (small(&p[0])?, number(&p[1])?);
            let (way, id) = (small(&p[2])?, small(&p[3])?);
            r.nest(3, true, |r| {
                r.attr(1, &[version]);
                match version {
                    1 => r.attr(2, &index.to_be_bytes()),
                    _ => r.attr(3, &[way]).attr(4, &[id]),
                };
            });
        }
    }
    Some(r.header().to_vec())
}

/// The settings after `encap`: the number of their kind, and their attributes.
/// They end at the first word that is not one of them.
pub fn read(ip: &mut Ip, words: &mut Words) -> Result<(u16, Vec<u8>)> {
    let kind = words.value()?;
    if kind == b"help" {
        return Err(help::of(help::Object::Route));
    }
    let n = place(&KINDS, kind).ok_or_else(|| bad(kind, "encap type"))?;
    let mut own = Settings {
        attrs: Request::new(0, 0, &[]),
        seen: vec![],
    };
    match kind {
        b"mpls" => {
            let labels = Prefix::address(words.value()?, MPLS)?;
            own.attrs.attr(1, &labels.bytes);
            while words.peek() == Some(b"ttl") {
                words.next();
                let word = words.value()?;
                own.put(2, "ttl", word, &[byte(word, "ttl")?])?
            }
        }
        b"ip" | b"ip6" => read_ip(ip, words, &mut own, kind == b"ip")?,
        b"ila" => {
            let word = words.value()?;
            let groups = word.split(|&b| b == b':').map(|g| digits(g, 16));
            let groups = groups.map(|g| u16::try_from(g?).ok());
            let locator: Option<Vec<u16>> = groups.collect();
            let locator = locator.filter(|g| g.len() == 4);
            let locator = locator.ok_or_else(|| say(&[b"Bad locator: ", word], 1))?;
            let bytes: Vec<_> = locator.iter().flat_map(|g| g.to_be_bytes()).collect();
            own.attrs.attr(1, &bytes);
            let lists: [(&str, u16, &[&str]); 3] = [
                ("csum-mode", 7, &CHECKSUMS),
                ("ident-type", 8, &IDENTIFIERS),
                ("hook-type", 9, &HOOKS),
            ];
            while let Some((option, attr, list)) =
                lists.iter().find(|l| words.peek() == Some(l.0.as_bytes()))
            {
                words.next();
                let word = words.value()?;
                let n = match place(list, word) {
                    // The kernel takes this one from a link's settings alone, and says so.
                    None if word == b"use-format" && *attr == 8 => 7,
                    n => n.ok_or_else(|| bad(word, option))?,
                };
                own.put(*attr, option, word, &[n as u8])?
            }
        }
        b"seg6" => {
            let (mut mode, mut list, mut hmac) = (None, None, None);
            while let Some(key) = words.peek() {
                match key {
                    b"mode" => {
                        words.next();
                        let word = words.value()?;
                        own.once(1, "mode", word)?;
                        mode = Some(place(&MODES, word).ok_or_else(|| bad(word, "mode"))?)
                    }
                    b"segs" => {
                        words.next();
                        let word = words.value()?;
                        own.once(2, "segs", word)?;
                        if mode.is_none() {
                            return Err(wrong(word, "\"segs\" provided before \"mode\"\n"));
                        }
                        list = Some(word)
                    }
                    b"hmac" => {
                        words.next();
                        let word = words.value()?;
                        own.once(3, "hmac", word)?;
                        hmac = Some(number(word).ok_or_else(|| bad(word, "hmac"))?)
                    }
                    _ => break,
                }
            }
            let (Some(mode), Some(list)) = (mode, list) else {
                let name = if mode.is_some() { "segs" } else { "mode" };
                return Err(missing(name));
            };
            let mut data = (mode as u32).to_ne_bytes().to_vec();
            data.extend(segments(list, hmac, mode == 0)?);
            own.attrs.attr(1, &data);
        }
        b"seg6local" => read_local(ip, words, &mut own)?,
        b"xfrm" => {
            let mut given = false;
            while let Some(key @ (b"if_id" | b"link_dev")) = words.peek() {
                words.next();
                let word = words.value()?;
                if key == b"if_id" {
                    let n = number(word).filter(|&n| n != 0);
                    let n = n.ok_or_else(|| bad(word, "if_id"))?;
                    own.put(1, "if_id", word, &n.to_ne_bytes())?;
                    given = true
                } else {
                    let index = ip
                        .index(word)
                        .map_err(|_| say(&[b"Cannot find device \"", word, b"\""], 255))?;
                    own.put(2, "link_dev", word, &index.to_ne_bytes())?
                }
            }
            if !given {
                return Err(missing("if_id"));
            }
        }
        _ => {
            return Err(say(&[b"ip: encap \"", kind, b"\" is not supported"], 1));
        }
    }
    Ok((n as u16 + 1, own.attrs.header().to_vec()))
}
pub fn missing(option: &str) -> io::Error {
    say(
        &[b"Error: argument \"", option.as_bytes(), b"\" is required"],
        255,
    )
}
fn read_ip(ip: &mut Ip, words: &mut Words, own: &mut Settings, four: bool) -> Result<()> {
    let family = if four { INET } else { INET6 };
    let mut flags = 0u16;
    while let Some(key) = words.peek() {
        let name = String::from_utf8_lossy(key);
        match (key, four) {
            (b"id", _) => {
                words.next();
                let word = words.value()?;
                let id = wide(word).ok_or_else(|| bad(word, "id"))?;
                own.put(1, "id", word, &id.to_be_bytes())?
            }
            (b"dst" | b"src", _) => {
                words.next();
                let word = words.value()?;
                let address = Prefix::address(word, family)?;
                let attr = if key == b"dst" { 2 } else { 3 };
                own.put(attr, &name, word, &address.bytes)?
            }
            (b"ttl", true) | (b"hoplimit", false) => {
                words.next();
                let word = words.value()?;
                own.put(4, &name, word, &[byte(word, &name)?])?
            }
            (b"tos", true) | (b"tc", false) => {
                words.next();
                let word = words.value()?;
                let why = format!("\"{name}\" value is invalid\n");
                let n = ip.byte(Set::Field, word, &why)?;
                own.put(5, &name, word, &[n])?
            }
            (b"key" | b"csum" | b"seq", _) => {
                words.next();
                let bit = FLAGS
                    .iter()
                    .find(|f| f.1.as_bytes() == key)
                    .map_or(0, |f| f.0);
                if flags & bit != 0 {
                    return Err(garbage(&name, key));
                }
                flags |= bit
            }
            (b"geneve_opts" | b"vxlan_opts" | b"erspan_opts", _) => {
                words.next();
                let word = words.value()?;
                let data = tunnel_options(&name, word).ok_or_else(|| bad(word, &name))?;
                own.once(IP_OPTIONS, &name, word)?;
                own.attrs.nest(IP_OPTIONS, true, |r| {
                    r.raw(&data);
                });
            }
            _ => break,
        }
    }
    if flags != 0 {
        own.attrs.attr(6, &flags.to_be_bytes());
    }
    Ok(())
}
fn read_local(ip: &mut Ip, words: &mut Words, own: &mut Settings) -> Result<()> {
    const INSERT: usize = 9;
    let mut action = None;
    let mut list: Option<(&[u8], Option<u32>)> = None;
    while let Some(key) = words.peek() {
        match key {
            b"action" => {
                words.next();
                let word = words.value()?;
                let n = place(&ACTIONS, word).ok_or_else(|| bad(word, "action"))? + 1;
                own.put(1, "action", word, &(n as u32).to_ne_bytes())?;
                action = Some(n)
            }
            b"table" | b"vrftable" => {
                words.next();
                let word = words.value()?;
                let n = ip.numbered(Set::Table, word, "invalid table id\n")?;
                let (attr, name) = if key == b"table" {
                    (3, "table")
                } else {
                    (9, "vrftable")
                };
                own.put(attr, name, word, &n.to_ne_bytes())?
            }
            b"nh4" | b"nh6" => {
                words.next();
                let word = words.value()?;
                let (attr, name, family) = match key {
                    b"nh4" => (4, "nh4", INET),
                    _ => (5, "nh6", INET6),
                };
                own.put(attr, name, word, &Prefix::address(word, family)?.bytes)?
            }
            b"iif" | b"oif" => {
                words.next();
                let word = words.value()?;
                let (attr, name) = if key == b"iif" {
                    (6, "iif")
                } else {
                    (7, "oif")
                };
                let index = ip.index(word)?;
                own.put(attr, name, word, &index.to_ne_bytes())?
            }
            b"srh" => {
                words.next();
                own.once(2, "srh", key)?;
                let word = words.value()?;
                if word != b"segs" {
                    return Err(wrong(word, "missing \"segs\" attribute for srh\n"));
                }
                let segs = words.value()?;
                let mut hmac = None;
                if words.peek() == Some(b"hmac") {
                    words.next();
                    let word = words.value()?;
                    hmac = Some(number(word).ok_or_else(|| bad(word, "hmac"))?)
                }
                list = Some((segs, hmac))
            }
            b"count" => {
                words.next();
                own.once(10, "count", key)?;
                own.attrs.nest(10, true, |r| {
                    for attr in [2, 3, 4] {
                        r.attr(attr, &[0; 8]);
                    }
                });
            }
            b"flavors" => {
                words.next();
                let word = words.value()?;
                own.once(11, "flavors", word)?;
                let mut bits = 0u32;
                for name in word.split(|&b| b == b',') {
                    let bit = place(&FLAVORS, name).map(|n| 2 << n);
                    let bit = bit.filter(|bit| bits & bit == 0);
                    let why = "invalid \"flavors\" attribute\n";
                    bits |= bit.ok_or_else(|| wrong(word, why))?
                }
                let mut lengths = vec![];
                let compressed = bits & 16 != 0;
                for (option, attr, name) in [
                    (&b"lblen"[..], 2, "locator-block length"),
                    (b"nflen", 3, "locator-node function length"),
                ] {
                    if compressed && words.peek() == Some(option) {
                        words.next();
                        lengths.push((attr, byte(words.value()?, name)?))
                    }
                }
                own.attrs.nest(11, true, |r| {
                    r.u32(1, bits);
                    for (attr, n) in &lengths {
                        r.attr(*attr, &[*n]);
                    }
                });
            }
            b"endpoint" => {
                let text = b"ip: encap \"seg6local endpoint\" is not supported";
                return Err(say(&[text], 1));
            }
            _ => break,
        }
    }
    let action = action.ok_or_else(|| say(&[b"Missing action type"], 255))?;
    if let Some((segs, hmac)) = list {
        own.attrs.attr(2, &segments(segs, hmac, action == INSERT)?);
    }
    Ok(())
}

/// The labels of a stack (RFC 3032).
pub fn labels(data: &[u8]) -> String {
    let labels = data.chunks_exact(4);
    let labels = labels.map(|l| u32::from_be_bytes([l[0], l[1], l[2], l[3]]) >> 12);
    let labels: Vec<_> = labels.map(|l| l.to_string()).collect();
    labels.join("/")
}
fn plain(bytes: &[u8]) -> String {
    address(bytes).map_or_else(String::new, |a| bu_inet::presentation(a).to_string())
}
/// The fields of one encapsulation, as text and as JSON.
struct Shown<'r> {
    row: &'r mut Row,
    json: crate::out::Fields,
}
impl Shown<'_> {
    fn field(&mut self, name: &'static str, value: impl std::fmt::Display + Into<Json>) {
        self.row.text(format!("{name} {value} "));
        self.json.push((name, value.into()))
    }
    fn name(&mut self, key: &'static str, list: &[&str], n: usize, other: &str) {
        let name = list.get(n).copied().unwrap_or(other);
        self.row.text(format!("{} {name} ", key.replace('_', "-")));
        self.json.push((key, name.into()))
    }
    /// The segments of a header, the first one first, and the key of its HMAC.
    fn segments(&mut self, header: &[u8]) -> crate::out::Fields {
        let last = header.get(4).copied().unwrap_or(0);
        let rest = header.get(8..).unwrap_or_default();
        let count = (usize::from(last) + 1).min(rest.len() / 16);
        let (list, rest) = rest.split_at(count * 16);
        let list: Vec<_> = list.chunks_exact(16).rev().map(plain).collect();
        self.row
            .text(format!("segs {count} [ {} ] ", list.join(" ")));
        let mut json = vec![("segs", Json::words(list))];
        if let [5, _, _, _, a, b, c, d, ..] = *rest {
            let key = u32::from_be_bytes([a, b, c, d]);
            self.row.text(format!("hmac {key:x} "));
            json.push(("hmac", format!("{key:#x}").into()))
        }
        json
    }
}

impl Ip<'_> {
    /// `kind` and `data` are the numbers of the two attributes.
    pub fn route_encap(
        &mut self,
        row: &mut Row,
        attrs: &Attrs,
        kind: u16,
        data: u16,
    ) -> Result<()> {
        let (Some(n), Some(own)) = (attrs.u16(kind), attrs.get(data)) else {
            return Ok(());
        };
        let own = Attrs::parse(own)?;
        let name = n.checked_sub(1).and_then(|i| KINDS.get(usize::from(i)));
        let name = name.copied().unwrap_or("unknown");
        row.text(format!(" encap {name} "));
        let mut s = Shown {
            row,
            json: vec![("encap_type", name.into())],
        };
        match name {
            "mpls" => {
                let labels = labels(own.get(1).unwrap_or_default());
                s.row.text(format!(" {labels} "));
                s.json.push(("dst", labels.into()));
                if let Some(ttl) = own.u8(2) {
                    s.field("ttl", u32::from(ttl))
                }
            }
            "ip" | "ip6" => self.encap_ip(&mut s, &own, name == "ip")?,
            "ila" => {
                if let Some(l) = own.get(1).filter(|l| l.len() == 8) {
                    let groups = l.chunks(2).map(|g| u16::from_be_bytes([g[0], g[1]]));
                    let groups: Vec<_> = groups.map(|g| format!("{g:x}")).collect();
                    s.row.text(format!(" {} ", groups.join(":")));
                    s.json.push(("locator", groups.join(":").into()))
                }
                let lists: [(_, _, &[&str]); 3] = [
                    (7, "csum_mode", &CHECKSUMS),
                    (8, "ident_type", &IDENTIFIERS),
                    (9, "hook_type", &HOOKS),
                ];
                for (attr, key, list) in lists {
                    if let Some(n) = own.u8(attr) {
                        s.row.text(" ");
                        s.name(key, list, n.into(), "unknown")
                    }
                }
            }
            "seg6" => {
                if let Some((mode, header)) = own.get(1).and_then(|d| d.split_at_checked(4)) {
                    let mode = word(mode, 0).unwrap_or(0) as usize;
                    s.name("mode", &MODES, mode, "<unknown>");
                    let json = s.segments(header);
                    s.json.extend(json)
                }
            }
            "seg6local" => self.encap_local(&mut s, &own)?,
            "bpf" => {
                for (attr, way) in [(1, "in"), (2, "out"), (3, "xmit")] {
                    if own.get(attr).is_some() {
                        let name = own.nest(attr)?.text(2).unwrap_or_default().to_vec();
                        s.field(way, String::from_utf8_lossy(&name).into_owned())
                    }
                }
                if let Some(room) = own.u32(4) {
                    s.row.text(format!(" {room} "));
                    s.json.push(("headroom", room.into()))
                }
            }
            "rpl" => {
                // The header of RFC 6554, whole as the kernel keeps it.
                let list = own.get(1).and_then(|h| h.get(8..)).unwrap_or_default();
                let list: Vec<_> = list.chunks_exact(16).rev().map(plain).collect();
                s.row
                    .text(format!("segs {} [ {} ] ", list.len(), list.join(" ")));
                s.json.push(("segs", Json::words(list)))
            }
            "ioam6" => encap_ioam(&mut s, &own),
            "xfrm" => {
                if let Some(id) = own.u32(1) {
                    s.field("if_id", id)
                }
                if let Some(d) = own.u32(2) {
                    let name = self.link_name(d)?;
                    s.field("link_dev", String::from_utf8_lossy(&name).into_owned())
                }
            }
            _ => (),
        }
        let json = Json::Object(s.json);
        row.put("encap", json);
        Ok(())
    }
    fn encap_ip(&mut self, s: &mut Shown, own: &Attrs, four: bool) -> Result<()> {
        let id = own.get(1).and_then(|b| b.try_into().ok());
        if let Some(id) = id.map(u64::from_be_bytes) {
            s.field("id", id)
        }
        for (attr, word) in [(3, "src"), (2, "dst")] {
            if let Some(a) = own.get(attr) {
                let text = self.address_text(a);
                s.row.paint(
                    Self::paint(a),
                    [word.as_bytes(), b" ", &text, b" "].concat(),
                );
                s.json.push((word, text.into()))
            }
        }
        let words = if four {
            [(4, "ttl"), (5, "tos")]
        } else {
            [(4, "hoplimit"), (5, "tc")]
        };
        for (attr, word) in words {
            if let Some(n) = own.u8(attr) {
                s.field(word, u32::from(n))
            }
        }
        let bits = own.get(6).and_then(|b| b.try_into().ok());
        let bits = bits.map_or(0, u16::from_be_bytes);
        for (bit, word) in FLAGS {
            if bits & bit != 0 {
                s.row.text(format!("{word} "));
                s.json.push((word, true.into()))
            }
        }
        let options = own.nest(IP_OPTIONS)?;
        if options.get(1).is_some() {
            // Class, type, and data of each option follow each other.
            let geneve = options.nest(1)?;
            let (mut text, mut json) = (vec![], vec![]);
            for option in geneve.0.chunks_exact(3) {
                let class = option[0].1.try_into().map_or(0, u16::from_be_bytes);
                let kind = option[1].1.first().copied().unwrap_or(0);
                let data: String = option[2].1.iter().map(|b| format!("{b:02x}")).collect();
                text.push(format!("{class}:{kind}:{data}"));
                json.push(Json::Object(vec![
                    ("class", u32::from(class).into()),
                    ("type", u32::from(kind).into()),
                    ("data", data.into()),
                ]))
            }
            s.row.text(format!("\n\tgeneve_opts {} ", text.join(",")));
            s.json.push(("geneve_opts", Json::Array(json)))
        }
        if options.get(2).is_some() {
            let policy = options.nest(2)?.u32(1).unwrap_or(0);
            s.row.text(format!("\n\tvxlan_opts {policy} "));
            let own = Json::Object(vec![("gbp", policy.into())]);
            s.json.push(("vxlan_opts", Json::Array(vec![own])))
        }
        if options.get(3).is_some() {
            let span = options.nest(3)?;
            let index = span.get(2).and_then(|b| b.try_into().ok());
            let n = |attr| u32::from(span.u8(attr).unwrap_or(0));
            let fields = [
                ("ver", n(1)),
                ("index", index.map_or(0, u32::from_be_bytes)),
                ("dir", n(3)),
                ("hwid", n(4)),
            ];
            let text = fields.map(|f| f.1.to_string()).join(":");
            s.row.text(format!("\n\terspan_opts {text} "));
            let fields = fields.map(|(key, n)| (key, n.into()));
            let own = Json::Object(fields.into());
            s.json.push(("erspan_opts", Json::Array(vec![own])))
        }
        Ok(())
    }
    fn encap_local(&mut self, s: &mut Shown, own: &Attrs) -> Result<()> {
        if let Some(n) = own.u32(1) {
            let other = if n == 0 { "<unknown>" } else { "<invalid>" };
            s.name("action", &ACTIONS, (n as usize).wrapping_sub(1), other)
        }
        if let Some(header) = own.get(2) {
            let json = s.segments(header);
            s.json.push(("srh", Json::Object(json)))
        }
        for (attr, key) in [(3, "table"), (9, "vrftable")] {
            if let Some(n) = own.u32(attr) {
                let name = self.name(Set::Table, n)?;
                s.field(key, String::from_utf8_lossy(&name).into_owned())
            }
        }
        for (attr, key) in [(4, "nh4"), (5, "nh6")] {
            if let Some(a) = own.get(attr) {
                s.field(key, plain(a))
            }
        }
        for (attr, key) in [(6, "iif"), (7, "oif")] {
            if let Some(d) = own.u32(attr) {
                let name = self.link_name(d)?;
                s.field(key, String::from_utf8_lossy(&name).into_owned())
            }
        }
        if own.get(8).is_some() {
            let name = own.nest(8)?.text(2).unwrap_or_default().to_vec();
            s.field("endpoint", String::from_utf8_lossy(&name).into_owned())
        }
        if own.get(10).is_some() && self.opt.stats > 0 {
            let counts = own.nest(10)?;
            let mut json = vec![];
            for (attr, key) in [(2, "packets"), (3, "bytes"), (4, "errors")] {
                let n = crate::link::counter(counts.get(attr).unwrap_or_default(), 0);
                s.row.text(format!("{key} {n} "));
                json.push((key, n.into()))
            }
            s.json.push(("stats64", Json::Object(json)))
        }
        if own.get(11).is_some() {
            let set = own.nest(11)?;
            let bits = set.u32(1).unwrap_or(0);
            let list = FLAVORS.iter().enumerate();
            let list: Vec<_> = list.filter(|(i, _)| bits & 2 << i != 0).collect();
            let list: Vec<_> = list.into_iter().map(|(_, name)| *name).collect();
            s.row.text(format!("flavors {} ", list.join(",")));
            s.json.push(("flavors", Json::words(list)));
            for (attr, key) in [(2, "lblen"), (3, "nflen")] {
                if let Some(n) = set.u8(attr) {
                    s.field(key, u32::from(n))
                }
            }
        }
        Ok(())
    }
}
/// In-situ measurements in IPv6 packets (RFC 9486), once in some packets.
fn encap_ioam(s: &mut Shown, own: &Attrs) {
    const MODES: [&str; 3] = ["inline", "encap", "auto"];
    let Some((((mode, trace), k), n)) = (own.u8(1).zip(own.get(3)))
        .zip(own.u32(4))
        .zip(own.u32(5))
        .filter(|t| t.0 .0 .1.len() >= 8)
    else {
        return;
    };
    s.row.text(format!("freq {k}/{n} "));
    s.json.extend([("freqk", k.into()), ("freqn", n.into())]);
    s.name("mode", &MODES, usize::from(mode).wrapping_sub(1), "unknown");
    for (attr, key) in [(6, "tunsrc"), (2, "tundst")] {
        if let Some(a) = own.get(attr) {
            s.field(key, plain(a))
        }
    }
    let kind = u32::from_be_bytes([0, trace[4], trace[5], trace[6]]);
    s.field("trace", "prealloc".to_string());
    s.field("type", format!("{kind:#08x}"));
    s.field("ns", u32::from(u16::from_be_bytes([trace[0], trace[1]])));
    s.field("size", u32::from(trace[3]) * 4)
}
