//! Which packets go to which receive queue: the rules and the fields to hash
//! of -n and -N.
use crate::device::{refusal, run};
use crate::kernel::Tool;
use crate::old::{self, at, call, record};
use crate::rss::rings;
use crate::words::{octets, older, older_to, usage, usage_after, Words};
use bu_netcfg::{refuse, Result};
use std::fmt::Write as _;
use std::io::Write;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;

/// struct ethtool_rxnfc: the flow's type, a word of data, one rule, and then
/// the number of rules (or a context) and the places of the rules.
const BYTES: usize = 192;
const DATA: usize = 8;
const RULE: usize = 16;
const COUNT: usize = 184;
const PLACES: usize = 188;
/// In a rule, after its type: the fields of the packet, those that any type
/// can have, and a mask for each.
const FIELDS: usize = RULE + 4;
const OTHERS: usize = FIELDS + 52;
const MASK: usize = 72;
const COOKIE: usize = RULE + 152;
const PLACE: usize = RULE + 160;
/// Bits of a rule's type: it has a VLAN or a user's data, a destination
/// address of the link, and a context to spread its packets.
const HAS_VLAN: u32 = 1 << 31;
const HAS_MAC: u32 = 1 << 30;
const HAS_CONTEXT: u32 = 1 << 29;
/// Of the fields to hash: nothing is hashed, for the packets are dropped.
const DISCARD: u64 = 1 << 31;
/// Of the number of rules: the driver finds a rule's place itself.
const FINDS_PLACE: u64 = 1 << 31;
const ANY_PLACE: u32 = u32::MAX;

fn data(record: &[u8], at: usize) -> u64 {
    crate::kernel::number(record.get(at..at + 8)).unwrap_or(0)
}
/// What a field of a packet is.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Mac,
    V4,
    V6,
    Byte,
    Short,
    Word,
    Long,
}
use Field::*;
impl Field {
    fn bytes(self) -> usize {
        match self {
            Byte => 1,
            Short => 2,
            V4 | Word => 4,
            Mac => 6,
            Long => 8,
            V6 => 16,
        }
    }
    /// Read a value as it goes over the wire.
    fn read(self, word: &[u8]) -> Option<Vec<u8>> {
        let text = std::str::from_utf8(word).ok()?;
        match self {
            Mac => {
                let list = octets(word)?;
                (list.len() == 6).then_some(list)
            }
            V4 => Some(text.parse::<Ipv4Addr>().ok()?.octets().into()),
            V6 => Some(text.parse::<Ipv6Addr>().ok()?.octets().into()),
            _ => {
                let bytes = older(word)?.to_be_bytes();
                let (over, value) = bytes.split_at(8 - self.bytes());
                over.iter().all(|b| *b == 0).then(|| value.into())
            }
        }
    }
    fn show(self, value: &[u8]) -> String {
        match self {
            Mac => {
                let hex: Vec<_> = value.iter().map(|b| format!("{b:02X}")).collect();
                hex.join(":")
            }
            V4 => Ipv4Addr::from(<[u8; 4]>::try_from(value).unwrap_or_default()).to_string(),
            V6 => Ipv6Addr::from(<[u8; 16]>::try_from(value).unwrap_or_default()).to_string(),
            _ => format!("{:#x}", self.number(value)),
        }
    }
    fn number(self, value: &[u8]) -> u64 {
        value.iter().fold(0, |n, b| n << 8 | u64::from(*b))
    }
}
/// A field: its parameter for -N, its title for -n, its kind, and its place.
type Part = (&'static str, &'static str, Field, usize);
const FROM4: Part = ("src-ip", "Src IP addr", V4, 0);
const TO4: Part = ("dst-ip", "Dest IP addr", V4, 4);
const TOS: Part = ("tos", "TOS", Byte, 12);
const FROM6: Part = ("src-ip", "Src IP addr", V6, 0);
const TO6: Part = ("dst-ip", "Dest IP addr", V6, 16);
const CLASS: Part = ("tclass", "Traffic Class", Byte, 36);
/// The parts of each group of types, as they are shown. One without a title
/// can be set, and is a part of another that is shown.
const PORTS4: &[Part] = &[
    FROM4,
    TO4,
    TOS,
    ("src-port", "Src port", Short, 8),
    ("dst-port", "Dest port", Short, 10),
];
const SECURE4: &[Part] = &[FROM4, TO4, TOS, ("spi", "SPI", Word, 8)];
const RAW4: &[Part] = &[
    FROM4,
    TO4,
    TOS,
    ("l4proto", "Protocol", Byte, 14),
    ("l4data", "L4 bytes", Word, 8),
    ("spi", "", Word, 8),
    ("src-port", "", Short, 8),
    ("dst-port", "", Short, 10),
];
const PORTS6: &[Part] = &[
    FROM6,
    TO6,
    CLASS,
    ("src-port", "Src port", Short, 32),
    ("dst-port", "Dest port", Short, 34),
];
const SECURE6: &[Part] = &[FROM6, TO6, CLASS, ("spi", "SPI", Word, 32)];
const RAW6: &[Part] = &[
    FROM6,
    TO6,
    CLASS,
    ("l4proto", "Protocol", Byte, 37),
    ("l4data", "L4 bytes", Word, 32),
    ("spi", "", Word, 32),
    ("src-port", "", Short, 32),
    ("dst-port", "", Short, 34),
];
const ETHER: &[Part] = &[
    ("src", "Src MAC addr", Mac, 6),
    ("dst", "Dest MAC addr", Mac, 0),
    ("proto", "Ethertype", Short, 12),
];
/// Parts that a rule of any type can have, from OTHERS.
const EXTRA: [Part; 4] = [
    ("vlan-etype", "VLAN EtherType", Short, 8),
    ("vlan", "VLAN", Short, 10),
    ("user-def", "User-defined", Long, 12),
    ("dst-mac", "Dest MAC addr", Mac, 2),
];
/// Types of rules: the number, the word, the title, and the parts.
const TYPES: [(u32, &str, &str, &[Part]); 13] = [
    (1, "tcp4", "TCP over IPv4", PORTS4),
    (2, "udp4", "UDP over IPv4", PORTS4),
    (3, "sctp4", "SCTP over IPv4", PORTS4),
    (9, "ah4", "IPSEC AH over IPv4", SECURE4),
    (10, "esp4", "IPSEC ESP over IPv4", SECURE4),
    (RAW_V4, "ip4", "Raw IPv4", RAW4),
    (5, "tcp6", "TCP over IPv6", PORTS6),
    (6, "udp6", "UDP over IPv6", PORTS6),
    (7, "sctp6", "SCTP over IPv6", PORTS6),
    (11, "ah6", "IPSEC AH over IPv6", SECURE6),
    (12, "esp6", "IPSEC ESP over IPv6", SECURE6),
    (14, "ip6", "Raw IPv6", RAW6),
    (FRAME, "ether", "Raw Ethernet", ETHER),
];
const RAW_V4: u32 = 13;
const FRAME: u32 = 18;
/// Where a raw IPv4 rule says that it is for IPv4, and how.
const VERSION: usize = FIELDS + 13;
const VERSION4: u8 = 1;
/// Types of flows whose fields are hashed.
const FLOWS: [(&str, u32, &str); 24] = [
    ("tcp4", 1, "TCP over IPV4"),
    ("udp4", 2, "UDP over IPV4"),
    ("ah4", 4, "IPSEC AH/ESP over IPV4"),
    ("esp4", 4, "IPSEC AH/ESP over IPV4"),
    ("sctp4", 3, "SCTP over IPV4"),
    ("gtpc4", 15, "GTP-C over IPV4"),
    ("gtpc4t", 17, "GTP-C (include TEID) over IPV4"),
    ("gtpu4", 0x13, "GTP-U over IPV4"),
    ("gtpu4e", 0x19, "GTP-U and Extension Header over IPV4"),
    ("gtpu4u", 0x1b, "GTP-U PSC Uplink over IPV4"),
    ("gtpu4d", 0x1d, "GTP-U PSC Downlink over IPV4"),
    ("tcp6", 5, "TCP over IPV6"),
    ("udp6", 6, "UDP over IPV6"),
    ("ah6", 8, "IPSEC AH/ESP over IPV6"),
    ("esp6", 8, "IPSEC AH/ESP over IPV6"),
    ("sctp6", 7, "SCTP over IPV6"),
    ("gtpc6", 0x16, "GTP-C over IPV6"),
    ("gtpc6t", 0x18, "GTP-C (include TEID) over IPV6"),
    ("gtpu6", 0x14, "GTP-U over IPV6"),
    ("gtpu6e", 0x1a, "GTP-U and Extension Header over IPV6"),
    ("gtpu6u", 0x1c, "GTP-U PSC Uplink over IPV6"),
    ("gtpu6d", 0x1e, "GTP-U PSC Downlink over IPV6"),
    ("ether", FRAME, "Raw Ethernet"),
    ("", 0, ""),
];
/// The fields that can be hashed: the letter, the bit, and the words.
const HASHED: [(u8, u64, &str); 9] = [
    (b'm', 2, "L2DA"),
    (b'v', 4, "VLAN tag"),
    (b't', 8, "L3 proto"),
    (b's', 0x10, "IP SA"),
    (b'd', 0x20, "IP DA"),
    (b'f', 0x40, "L4 bytes 0 & 1 [TCP/UDP src port]"),
    (b'n', 0x80, "L4 bytes 2 & 3 [TCP/UDP dst port]"),
    (b'e', 0x100, "GTP TEID"),
    (b'r', DISCARD, ""),
];

/// Make a call, or word its refusal in two lines: the part that failed, and
/// what is not done therefore.
fn call_for(tool: &mut Tool, data: &mut [u8], part: &str, whole: &str) -> Result<()> {
    let dev = tool.dev.clone();
    match old::run(tool, &dev, data)? {
        Ok(()) => Ok(()),
        Err(e) => {
            let first = refusal(part, &e, 1).to_string();
            Err(refuse(format!("{}\n{whole}\n", first.trim_end()), 1))
        }
    }
}
fn flow(words: Words, context: Words) -> Result<(Vec<u8>, &'static str)> {
    let bad = || usage("");
    let name = words.first().filter(|w| !w.is_empty()).ok_or_else(bad)?;
    let flow = FLOWS.iter().find(|f| f.0.as_bytes() == *name).ok_or_else(bad)?;
    let mut data = record(&[0, flow.1], BYTES);
    match context {
        [] => (),
        [b"context", n] => {
            let n = older_to(n, u32::MAX).ok_or_else(bad)?;
            data[4..8].copy_from_slice(&(flow.1 | HAS_CONTEXT).to_ne_bytes());
            data[COUNT..COUNT + 4].copy_from_slice(&n.to_ne_bytes())
        }
        _ => return Err(bad()),
    }
    Ok((data, flow.2))
}
/// -n.
pub fn show(tool: &mut Tool, words: Words) -> Result<()> {
    match words {
        [] => list(tool),
        [b"rule", n] => {
            let place = older_to(n, i32::MAX as u32).ok_or_else(|| usage(""))?;
            let rule = fetch(tool, place, "Cannot get RX classification rule")?;
            match describe(&rule) {
                Ok(text) => writeln!(tool.out, "{text}")?,
                Err(why) => tool.say(format!("{why}\n").as_bytes()),
            }
            Ok(())
        }
        [b"rx-flow-hash", rest @ ..] => {
            let (mut record, title) = flow(rest, rest.get(1..).unwrap_or_default())?;
            record[..4].copy_from_slice(&call::FLOW_HASH.to_ne_bytes());
            run(
                tool,
                &mut record,
                "Cannot get RX network flow hashing options",
                1,
            )?;
            let mut text = String::new();
            if at(&record, 4) & HAS_CONTEXT != 0 {
                let _ = writeln!(text, "For RSS context {}:", at(&record, COUNT));
            }
            let fields = data(&record, DATA);
            if fields & DISCARD != 0 {
                let _ = writeln!(text, "{title} flows - All matching flows discarded on RX");
            } else {
                let _ = writeln!(
                    text,
                    "{title} flows use these fields for computing Hash flow key:"
                );
                let on = HASHED.iter().filter(|h| fields & h.1 != 0);
                for h in on.clone() {
                    let _ = writeln!(text, "{}", h.2);
                }
                if on.count() == 0 {
                    text.push_str("None\n")
                }
            }
            writeln!(tool.out, "{text}")
        }
        _ => Err(usage("")),
    }
}
fn count(tool: &mut Tool, whole: &str) -> Result<(u32, u64)> {
    let mut record = record(&[call::RULE_COUNT], BYTES);
    call_for(
        tool,
        &mut record,
        "rxclass: Cannot get RX class rule count",
        whole,
    )?;
    Ok((at(&record, COUNT), data(&record, DATA)))
}
/// The places of all rules, and how many there are.
fn places(tool: &mut Tool, n: u32, who: &str, whole: &str) -> Result<(Vec<u32>, u64)> {
    let n = n.min(1 << 20);
    let mut record = record(&[call::RULES], BYTES.max(PLACES + 4 * n as usize));
    record[COUNT..COUNT + 4].copy_from_slice(&n.to_ne_bytes());
    call_for(
        tool,
        &mut record,
        &format!("{who}: Cannot get RX class rules"),
        whole,
    )?;
    let has = at(&record, COUNT).min(n) as usize;
    let places = record[PLACES..].chunks_exact(4).take(has).map(|w| at(w, 0));
    Ok((places.collect(), data(&record, DATA)))
}
fn fetch(tool: &mut Tool, place: u32, whole: &str) -> Result<Vec<u8>> {
    let mut record = record(&[call::RULE], BYTES);
    record[PLACE..PLACE + 4].copy_from_slice(&place.to_ne_bytes());
    call_for(tool, &mut record, "rxclass: Cannot get RX class rule", whole)?;
    Ok(record)
}
fn list(tool: &mut Tool) -> Result<()> {
    const WHOLE: &str = "RX classification rule retrieval failed";
    // A port may know its rules, and not its rings.
    match rings(tool, "Cannot get RX rings", 1) {
        Ok(n) => writeln!(tool.out, "{n} RX rings available")?,
        Err(e) => tool.say(format!("{}\n", e.to_string().trim_end()).as_bytes()),
    }
    let (n, _) = count(tool, WHOLE)?;
    writeln!(tool.out, "Total {n} rules")?;
    let (places, _) = places(tool, n, "rxclass", WHOLE)?;
    for (i, place) in places.iter().enumerate() {
        let rule = fetch(tool, *place, WHOLE)?;
        if i == 0 {
            writeln!(tool.out)?
        }
        match describe(&rule) {
            Ok(text) => writeln!(tool.out, "{text}")?,
            Err(why) => tool.say(format!("{why}\n").as_bytes()),
        }
    }
    Ok(())
}
/// The lines of a rule.
fn describe(rule: &[u8]) -> std::result::Result<String, &'static str> {
    let whole = at(rule, RULE);
    let kind = whole & !(HAS_VLAN | HAS_MAC | HAS_CONTEXT);
    let Some((_, _, title, parts)) = TYPES.iter().find(|t| t.0 == kind) else {
        return Err("rxclass: Unknown flow type");
    };
    if kind == RAW_V4 && rule[VERSION] != VERSION4 {
        return Err("IPV4_USER_FLOW with wrong ip_ver");
    }
    let frame = kind == FRAME;
    let mut text = format!(
        "Filter: {}\n\t{} Type: {title}\n",
        at(rule, PLACE),
        if frame { "Flow" } else { "Rule" }
    );
    let mut line = |base: usize, part: &Part, given: bool| {
        let (_, title, field, place) = *part;
        let range = base + place..base + place + field.bytes();
        let value = &rule[range.clone()];
        // A mask has the bits that count; what is shown are those that do not.
        let mask = rule[range.start + MASK..range.end + MASK]
            .iter()
            .map(|b| if given { *b } else { !b })
            .collect::<Vec<_>>();
        let (value, mask) = match title {
            "Src port" | "Dest port" | "Protocol" => {
                (field.number(value).to_string(), field.show(&mask))
            }
            "SPI" => (field.number(value).to_string(), field.show(&mask)),
            "Ethertype" => (
                format!("0x{:X}", field.number(value)),
                format!("0x{:X}", field.number(&mask)),
            ),
            _ => (field.show(value), field.show(&mask)),
        };
        let _ = writeln!(text, "\t{title}: {value} mask: {mask}");
    };
    for part in parts.iter().filter(|p| !p.1.is_empty()) {
        line(FIELDS, part, false)
    }
    if whole & HAS_VLAN != 0 {
        for part in &EXTRA[..3] {
            line(OTHERS, part, false)
        }
    }
    if whole & HAS_MAC != 0 {
        line(OTHERS, &EXTRA[3], true)
    }
    let cookie = data(rule, COOKIE);
    let (queue, function) = (cookie as u32, (cookie >> 32) as u8);
    let _ = match (cookie as i64, function) {
        (-1, _) => writeln!(text, "\tAction: Drop"),
        (-2, _) => writeln!(text, "\tAction: Wake-on-LAN"),
        _ if whole & HAS_CONTEXT != 0 => writeln!(
            text,
            "\tAction: Direct to RSS Context {} (queue base offset: {queue})",
            at(rule, COUNT)
        ),
        (_, 0) => writeln!(text, "\tAction: Direct to queue {queue}"),
        (_, n) => writeln!(text, "\tAction: Direct to VF {} queue {queue}", n - 1),
    };
    Ok(text)
}
/// -N.
pub fn change(tool: &mut Tool, words: Words) -> Result<()> {
    let bad = || usage("");
    match words {
        [b"rx-flow-hash", rest @ ..] => {
            let letters = rest.get(1).ok_or_else(bad)?;
            let mut fields = 0;
            for letter in *letters {
                let known = HASHED.iter().find(|h| h.0 == *letter);
                fields |= known.ok_or_else(bad)?.1
            }
            let (mut record, _) = flow(rest, &rest[2..])?;
            record[..4].copy_from_slice(&call::FLOW_HASH_SET.to_ne_bytes());
            record[DATA..DATA + 8].copy_from_slice(&fields.to_ne_bytes());
            run(
                tool,
                &mut record,
                "Cannot change RX network flow hashing options",
                1,
            )
        }
        [b"flow-type", kind, rest @ ..] => insert(tool, kind, rest),
        [b"delete", n] => {
            let place = older_to(n, i32::MAX as u32).ok_or_else(bad)?;
            let mut record = record(&[call::RULE_DELETE], BYTES);
            record[PLACE..PLACE + 4].copy_from_slice(&place.to_ne_bytes());
            call_for(
                tool,
                &mut record,
                "rmgr: Cannot delete RX class rule",
                "Cannot delete classification rule",
            )
        }
        _ => Err(bad()),
    }
}
/// A rule as it was typed.
fn rule(kind: &[u8], words: Words, out: &mut dyn Write) -> Result<Vec<u8>> {
    let syntax = || usage_after("Add rule, invalid syntax");
    let kind = TYPES.iter().find(|t| t.1.as_bytes() == kind).ok_or_else(syntax)?;
    let mut rule = record(&[call::RULE_INSERT], BYTES);
    let mut put = |place: usize, value: &[u8]| {
        rule[place..place + value.len()].copy_from_slice(value);
    };
    put(PLACE, &ANY_PLACE.to_ne_bytes());
    if kind.0 == RAW_V4 {
        put(VERSION, &[VERSION4])
    }
    let mut whole = kind.0;
    let (mut action, mut queue, mut function) = (None, None, None);
    // The places that parameters were put to: none is put to twice.
    let mut taken: Vec<Range<usize>> = vec![];
    let mut words = words.iter();
    while let Some(name) = words.next() {
        let shown = String::from_utf8_lossy(name);
        let part = kind.3.iter().find(|p| p.0.as_bytes() == *name);
        let part = part.map(|p| (FIELDS, 0, p)).or_else(|| {
            // An Ethernet rule has the destination among its own fields.
            let some = &EXTRA[..if kind.0 == FRAME { 3 } else { 4 }];
            let part = some.iter().find(|p| p.0.as_bytes() == *name)?;
            Some((OTHERS, if part.2 == Mac { HAS_MAC } else { HAS_VLAN }, part))
        });
        let range = match (&part, *name) {
            (Some((base, _, p)), _) => base + p.3..base + p.3 + p.2.bytes(),
            (_, b"loc") => PLACE..PLACE + 4,
            (_, b"action") => COOKIE..COOKIE + 4,
            (_, b"queue") => COOKIE + 4..COOKIE + 5,
            (_, b"vf") => COOKIE + 5..COOKIE + 6,
            (_, b"context") => 0..0,
            _ => {
                writeln!(out, "Add rule, unrecognized option[{shown}]")?;
                return Err(usage(""));
            }
        };
        let word = words.next().ok_or_else(syntax)?;
        let invalid = |what: &str, word: &[u8]| {
            let word = String::from_utf8_lossy(word);
            usage_after(&format!("Invalid {shown} {what}[{word}]"))
        };
        let wrong = || invalid("value", word);
        if taken.iter().any(|t| t.start < range.end && range.start < t.end) {
            return Err(wrong());
        }
        taken.push(range.clone());
        let Some((_, bits, (_, _, field, _))) = part else {
            let word = *word;
            match *name {
                b"loc" => put(PLACE, &older_to(word, u32::MAX).ok_or_else(wrong)?.to_ne_bytes()),
                b"context" => {
                    let n = older_to(word, u32::MAX).ok_or_else(wrong)?;
                    whole |= HAS_CONTEXT;
                    put(COUNT, &n.to_ne_bytes())
                }
                b"action" => {
                    let below = |w| older(w).and_then(|n| 0i64.checked_sub_unsigned(n));
                    let n = match word.strip_prefix(b"-") {
                        Some(n) => below(n).map(|n| n as u64),
                        None => older(word),
                    };
                    action = Some(n.ok_or_else(wrong)?)
                }
                b"queue" => queue = Some(older_to(word, u32::MAX).ok_or_else(wrong)?),
                _ => function = Some(older_to(word, 255).ok_or_else(wrong)?),
            }
            continue;
        };
        whole |= bits;
        let value = field.read(word).ok_or_else(wrong)?;
        let mut mask = vec![0xff; field.bytes()];
        if words.as_slice().first() == Some(&&b"m"[..]) {
            words.next();
            let word = words.next().ok_or_else(syntax)?;
            let given = field.read(word).ok_or_else(|| invalid("mask", word))?;
            mask = given.iter().map(|b| !b).collect()
        }
        put(range.start, &value);
        put(range.start + MASK, &mask);
    }
    if action.is_some() && (queue.is_some() || function.is_some()) {
        let other = if queue.is_some() { "queue" } else { "vf" };
        return Err(usage_after(&format!("action and {other} are not compatible")));
    }
    let function = function.map_or(0, |n| u64::from(n) + 1);
    let cookie = action.unwrap_or(function << 32 | u64::from(queue.unwrap_or(0)));
    put(RULE, &whole.to_ne_bytes());
    put(COOKIE, &cookie.to_ne_bytes());
    Ok(rule)
}
fn insert(tool: &mut Tool, kind: &[u8], words: Words) -> Result<()> {
    const WHOLE: &str = "Cannot insert classification rule";
    let mut rule = rule(kind, words, tool.out)?;
    let find = at(&rule, PLACE) == ANY_PLACE;
    if find {
        let (n, how) = count(tool, WHOLE)?;
        if how & FINDS_PLACE == 0 {
            // The last free place, so that other rules come before this one.
            let (places, size) = places(tool, n, "rmgr", WHOLE)?;
            let mut used = places;
            used.sort_unstable_by(|a, b| b.cmp(a));
            used.dedup();
            let end = u32::try_from(size).unwrap_or(u32::MAX);
            let mut place = end.checked_sub(1);
            for p in used.iter().filter(|p| **p < end) {
                if Some(*p) != place {
                    break;
                }
                place = p.checked_sub(1)
            }
            let place = place.ok_or_else(|| {
                refuse(
                    format!("rmgr: Cannot find appropriate slot to insert rule\n{WHOLE}\n"),
                    1,
                )
            })?;
            rule[PLACE..PLACE + 4].copy_from_slice(&place.to_ne_bytes())
        }
    }
    call_for(tool, &mut rule, "rmgr: Cannot insert RX class rule", WHOLE)?;
    if find {
        writeln!(tool.out, "Added rule with ID {}", at(&rule, PLACE) as i32)?
    }
    Ok(())
}
