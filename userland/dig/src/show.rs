//! Messages as dig shows them: the header, the EDNS record's options, and
//! the sections.
use crate::{
    options::{opcode_name, prefix_address, Lookup, Session},
    text::{duration, question, rcode, rdata, record, Layout},
    wire::{grouped, name_text, type_name, Message, Reader, Record, SOA},
};
use std::fmt::Write;

/// Bytes in hex with the text that they hold.
fn dump(data: &[u8]) -> String {
    let hex: Vec<_> = data.iter().map(|b| format!("{b:02x}")).collect();
    format!("{} (\"{}\")", hex.join(" "), visible(data))
}
fn visible(data: &[u8]) -> String {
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
const ERRORS: [&str; 30] = [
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
/// One option's name and value, or none when the value is not as it should be.
fn option(code: u16, data: &[u8], sent: Option<&[u8]>) -> Option<(&'static str, String)> {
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
    let mut r = Reader {
        bytes: &opt.data,
        at: 0,
    };
    while let (Ok(code), Ok(len)) = (r.word(), r.word()) {
        let Ok(data) = r.take(len.into()) else {
            break;
        };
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
    let mut out = String::from(if sending {
        ";; Sending:\n"
    } else {
        ";; Got answer:\n"
    });
    let _ = write!(
        out,
        ";; ->>HEADER<<- opcode: {}, status: {}, id: {}\n;; flags:",
        opcode_name(m.opcode()),
        rcode(m.rcode()),
        m.id
    );
    let names = [
        (0x8000, "qr"),
        (0x400, "aa"),
        (0x200, "tc"),
        (0x100, "rd"),
        (0x80, "ra"),
        (0x20, "ad"),
        (0x10, "cd"),
    ];
    for (bit, name) in names {
        if m.flags & bit != 0 {
            let _ = write!(out, " {name}");
        }
    }
    if m.flags & 0x40 != 0 {
        out += "; MBZ: 0x4";
    }
    let [asked, answers, authority, additional] = m.counts;
    let _ = writeln!(
        out,
        "; QUERY: {asked}, ANSWER: {answers}, AUTHORITY: {authority}, ADDITIONAL: {additional}"
    );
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
        let line = |q: &crate::wire::Question| {
            format!(";{}\n", question(&q.name, q.ty, q.class, &l.style))
        };
        out += &section(titles[0], m.questions.iter().map(line).collect());
    }
    let mut first = transfer.as_ref().is_none_or(|t| t.first);
    let ordered = transfer.is_some();
    for (i, show) in [l.answer, l.authority, l.additional]
        .into_iter()
        .enumerate()
    {
        let records = &m.sections[i];
        if !show || records.is_empty() {
            continue;
        }
        let records = match ordered {
            true => records.iter().collect(),
            false => grouped(records),
        };
        let mut lines = String::new();
        for r in records {
            // A transfer ends with the SOA record that it starts with.
            if !(ordered && l.one_soa && r.ty == SOA && !first) {
                lines += &record(r, &layout);
                lines.push('\n');
            }
            first = false;
        }
        out += &section(titles[i + 1], lines);
    }
    if let Some(t) = transfer {
        t.first = first;
    }
    if let Some((tsig, _)) = m.tsig.as_ref().filter(|_| l.additional && l.comments) {
        let _ = writeln!(out, ";; TSIG PSEUDOSECTION:\n{}\n", record(tsig, &layout));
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
    let answer = if l.answer { &m.sections[0][..] } else { &[] };
    // A transfer keeps its order.
    let records = if ordered {
        answer.iter().collect()
    } else {
        grouped(answer)
    };
    for r in records {
        if l.trace {
            let _ = write!(out, "{} ", type_name(r.ty));
        }
        let _ = writeln!(out, "{}{after}", rdata(r, &layout));
    }
    out
}
/// A message that could not be read.
pub fn packet(bytes: &[u8], why: &str) -> String {
    let mut out = format!(";; Got bad packet: {why}\n{} bytes\n", bytes.len());
    for line in bytes.chunks(16) {
        let hex: String = line.iter().map(|b| format!("{b:02x} ")).collect();
        let text = line.iter().map(|b| {
            if b.is_ascii_graphic() {
                char::from(*b)
            } else {
                '.'
            }
        });
        let _ = writeln!(out, "{hex:<48}         {}", text.collect::<String>());
    }
    out
}
