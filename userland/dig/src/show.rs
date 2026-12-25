//! Messages as dig shows them: the header, the EDNS record's options, and
//! the sections.
use crate::options::{prefix_address, Lookup, Session};
use bu_dns::{
    text::{self, duration, question, rdata, record, Layout},
    wire::{name_text, type_name, Message, Question, Reader, Record, SOA},
};
use std::fmt::Write;

/// Bytes in hex with the text that they hold.
fn dump(data: &[u8]) -> String {
    let hex: Vec<_> = data.iter().map(|b| format!("{b:02x}")).collect();
    format!("{} (\"{}\")", hex.join(" "), visible(data))
}
pub fn visible(data: &[u8]) -> String {
    let show = |b: &u8| {
        if matches!(b, b' '..=b'~') {
            char::from(*b)
        } else {
            '.'
        }
    };
    data.iter().map(show).collect()
}
/// What an extended error's number means (RFC 8914).
pub const ERRORS: [&str; 30] = [
    "Other",
    "Unsupported DNSKEY Algorithm",
    "Unsupported DS Digest Type",
    "Stale Answer",
    "Forged Answer",
    "DNSSEC Indeterminate",
    "DNSSEC Bogus",
    "Signature Expired",
    "Signature Not Yet Valid",
    "DNSKEY Missing",
    "RRSIGs Missing",
    "No Zone Key Bit Set",
    "NSEC Missing",
    "Cached Error",
    "Not Ready",
    "Blocked",
    "Censored",
    "Filtered",
    "Prohibited",
    "Stale NXDOMAIN Answer",
    "Not Authoritative",
    "Not Supported",
    "No Reachable Authority",
    "Network Error",
    "Invalid Data",
    "Signature Expired before Valid",
    "Too Early",
    "Unsupported NSEC3 Iterations Value",
    "Unable to conform to policy",
    "Synthesized",
];
/// The numbers of a long-lived query (RFC 8764 section 3.2) without its
/// identifier, which is in the bytes from 6 to 14.
pub fn long_lived(code: u16, data: &[u8]) -> Option<[u32; 4]> {
    let mut r = Reader { bytes: data, at: 0 };
    let mut word = || r.word().ok().map(u32::from);
    let start = [word()?, word()?, word()?];
    let lease = data.get(14..18).filter(|_| code == 1 && data.len() == 18)?;
    let [version, opcode, error] = start;
    let lease = u32::from_be_bytes(lease.try_into().ok()?);
    Some([version, opcode, error, lease])
}
/// What the options of an EDNS record hold, each with its number.
pub fn options(opt: &Record) -> Vec<(u16, &[u8])> {
    let mut found = Vec::new();
    let mut rest = &opt.data[..];
    while let [a, b, c, d, more @ ..] = rest {
        let size = usize::from(u16::from_be_bytes([*c, *d]));
        let Some((data, next)) = more.split_at_checked(size) else {
            break;
        };
        found.push((u16::from_be_bytes([*a, *b]), data));
        rest = next;
    }
    found
}
/// One option's name and value, or none when the value is not as it should be.
pub fn option(code: u16, data: &[u8], sent: Option<&[u8]>) -> Option<(&'static str, String)> {
    if let Some([version, opcode, error, lease]) = long_lived(code, data) {
        let id = u64::from_be_bytes(data[6..14].try_into().ok()?);
        let text = format!(
            "Version: {version}, Opcode: {opcode}, Error: {error}, Identifier: {id}, \
             Lifetime: {lease}"
        );
        return Some(("LLQ", text));
    }
    let mut r = Reader { bytes: data, at: 0 };
    let words = |data: &[u8]| {
        let all: Vec<_> = data
            .chunks(2)
            .map(|w| u16::from_be_bytes([w[0], w[1]]).to_string())
            .collect();
        all.join(", ")
    };
    let text = || {
        if data.is_empty() {
            String::new()
        } else {
            dump(data)
        }
    };
    Some(match code {
        1 => ("LLQ", text()),
        2 if matches!(data.len(), 4 | 8) => {
            let lease = r.long().ok()?;
            let value = match r.long() {
                Ok(key) => format!(
                    "{lease}/{key} ({}/{})",
                    duration(lease, false),
                    duration(key, false)
                ),
                Err(_) => format!("{lease} ({})", duration(lease, false)),
            };
            ("UPDATE-LEASE", value)
        }
        3 => ("NSID", text()),
        5 => ("DAU", text()),
        6 => ("DHU", text()),
        7 => ("N3U", text()),
        8 if data.len() >= 4 => {
            let (family, from, to) = (r.word().ok()?, r.byte().ok()?, r.byte().ok()?);
            let address = prefix_address(family, r.rest())?;
            ("CLIENT-SUBNET", format!("{address}/{from}/{to}"))
        }
        9 if data.is_empty() => ("EXPIRE", String::new()),
        9 if data.len() == 4 => {
            let n = r.long().ok()?;
            ("EXPIRE", format!("{n} ({})", duration(n, false)))
        }
        10 if !data.is_empty() => {
            let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
            // A server returns the client's 8 bytes with its own after them.
            let state = match sent {
                None => "",
                Some(sent) if data == sent => " (echoed)",
                Some(sent) if data.len() >= 16 && sent.get(..8) == data.get(..8) => " (good)",
                Some(_) => " (bad)",
            };
            ("COOKIE", hex + state)
        }
        11 if data.is_empty() => ("TCP-KEEPALIVE", String::new()),
        11 if data.len() == 2 => {
            let n = r.word().ok()?;
            ("TCP-KEEPALIVE", format!("{}.{} secs", n / 10, n % 10))
        }
        12 if data.is_empty() => ("PADDING", String::new()),
        12 => ("PADDING", format!("({} bytes)", data.len())),
        13 | 18 => {
            let name = r.name().ok().filter(|_| r.at == data.len())?;
            let name = name_text(&name);
            let name = if name.len() > 1 {
                name.trim_end_matches('.')
            } else {
                &name
            };
            (
                if code == 13 {
                    "CHAIN"
                } else {
                    "Report-Channel"
                },
                format!("\"{name}\""),
            )
        }
        14 if !data.is_empty() && data.len() % 2 == 0 => ("KEY-TAG", words(data)),
        15 if data.len() >= 2 => {
            let n = r.word().ok()?;
            let mut value = n.to_string();
            if let Some(what) = ERRORS.get(usize::from(n)) {
                let _ = write!(value, " ({what})");
            }
            if r.at < data.len() {
                let _ = write!(value, ": ({})", visible(r.rest()));
            }
            ("EDE", value)
        }
        16 if data.len() == 2 => ("CLIENT-TAG", words(data)),
        17 if data.len() == 2 => ("SERVER-TAG", words(data)),
        _ => return None,
    })
}
/// The EDNS record. `sent` is the cookie to compare the reply's with.
fn edns(opt: &Record, sent: Option<&[u8]>, padded: bool) -> String {
    let (version, flags) = (opt.ttl >> 16 & 255, opt.ttl as u16);
    let mut out = format!(";; OPT PSEUDOSECTION:\n; EDNS: version: {version}, flags:");
    for (bit, name) in [(0x8000, " do"), (0x4000, " co")] {
        if flags & bit != 0 {
            out += name;
        }
    }
    out.push(';');
    if flags & 0x3fff != 0 {
        let _ = write!(out, " MBZ: {:#06x},", flags & 0x3fff);
    }
    let _ = writeln!(out, " udp: {}", opt.class);
    for (code, data) in options(opt) {
        let (name, value) = option(code, data, sent)
            .map(|(name, value)| (name.to_owned(), value))
            .unwrap_or_else(|| match data {
                [] => (format!("OPT={code}"), String::new()),
                _ => (format!("OPT={code}"), dump(data)),
            });
        let _ = write!(out, "; {name}:");
        // The size of the padding is not known until the query is ready.
        let unknown = padded && code == 12;
        if !value.is_empty() && !unknown {
            let _ = write!(out, " {value}");
        }
        out.push('\n');
    }
    out
}
fn header(m: &Message, sending: bool) -> String {
    let title = if sending { "Sending" } else { "Got answer" };
    let mut out = format!(";; {title}:\n{}", text::header(m));
    if !sending && m.flags & 0x180 == 0x100 {
        out += ";; WARNING: recursion requested but not available\n";
    }
    if m.left > 0 {
        let _ = writeln!(out, ";; WARNING: Message has {} extra bytes at end", m.left);
    }
    out + "\n"
}
/// What a transfer has shown so far, for `+onesoa`.
pub struct Transfer {
    pub first: bool,
}
/// The sections to show, each with its number. A transfer keeps the order of
/// the records.
pub fn sections<'a>(
    m: &'a Message,
    l: &Lookup,
    transfer: Option<&mut Transfer>,
) -> Vec<(usize, Vec<&'a Record>)> {
    let ordered = transfer.is_some();
    let mut first = transfer.as_ref().is_none_or(|t| t.first);
    let wanted = [l.answer, l.authority, l.additional];
    let mut all = Vec::new();
    for i in (0..3).filter(|i| wanted[*i] && !m.sections[*i].is_empty()) {
        let mut records = match ordered {
            true => m.sections[i].iter().collect(),
            false => m.records(i),
        };
        records.retain(|r| {
            // A transfer ends with the SOA record that it starts with.
            let again = ordered && l.one_soa && r.ty == SOA && !first;
            first = false;
            !again
        });
        all.push((i, records));
    }
    if let Some(t) = transfer {
        t.first = first;
    }
    all
}
/// The parts of a message that the options ask for.
pub fn message(
    m: &Message,
    l: &Lookup,
    s: &Session,
    sending: bool,
    sent: Option<&[u8]>,
    transfer: Option<&mut Transfer>,
) -> String {
    let layout = Layout {
        style: &l.style,
        split: s.split,
        short: false,
    };
    let mut out = String::new();
    if l.comments {
        out += &header(m, sending);
        if let Some(opt) = &m.opt {
            out += &edns(opt, sent, sending && l.padding > 0);
        } else if !sending && l.has_edns() && matches!(m.rcode(), 1 | 4) {
            let code = text::rcode(m.rcode());
            let first = if l.dnssec { "+nodnssec " } else { "" };
            let _ = writeln!(
                out,
                ";; WARNING: EDNS query returned status {code} - retry with '{first}+noedns'\n"
            );
        }
    }
    let titles = match m.opcode() {
        5 => ["ZONE", "PREREQUISITE", "UPDATE", "ADDITIONAL"],
        _ => ["QUESTION", "ANSWER", "AUTHORITY", "ADDITIONAL"],
    };
    let section = |title: &str, lines: String| match l.comments {
        true => format!(";; {title} SECTION:\n{lines}\n"),
        false => lines,
    };
    if l.question && (sending || !m.questions.is_empty()) {
        let line = |q: &Question| format!(";{}\n", question(&q.name, q.ty, q.class, &l.style));
        out += &section(titles[0], m.questions.iter().map(line).collect());
    }
    let zone = transfer.is_some();
    for (i, records) in sections(m, l, transfer) {
        let line = |r: &Record| record(r, &layout) + "\n";
        out += &section(titles[i + 1], records.into_iter().map(line).collect());
    }
    if let Some((tsig, _)) = m.tsig.as_ref().filter(|_| l.additional) {
        let line = record(tsig, &layout);
        // In a zone, the signature is a record like the others.
        let _ = match l.comments && !zone {
            true => writeln!(out, ";; TSIG PSEUDOSECTION:\n{line}\n"),
            false => writeln!(out, "{line}"),
        };
    }
    out
}
/// Only the answer's data. `after` tells where it came from.
pub fn short(m: &Message, l: &Lookup, s: &Session, after: &str, ordered: bool) -> String {
    let layout = Layout {
        style: &l.style,
        split: s.split,
        short: true,
    };
    let mut out = String::new();
    // A later message of a transfer can lack the question that tells of one.
    let records = match (l.answer, ordered) {
        (false, _) => Vec::new(),
        (_, true) => m.sections[0].iter().collect(),
        _ => m.records(0),
    };
    for r in records {
        if l.trace {
            let _ = write!(out, "{} ", type_name(r.ty));
        }
        let _ = writeln!(out, "{}{after}", rdata(r, &layout));
    }
    out
}
