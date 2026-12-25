//! A small DNS server for dig, host, and nslookup, on UDP and TCP, and over TLS,
//! HTTP/2, and behind the header of a proxy. It answers for
//! the zone `test.` from RFC 1035's records and the later types it names.
//! `echo.test.` answers with the query itself, so a golden records the bytes
//! that the reference sent, and with what came around it. The server runs until the driver ends the case
//! with an empty connection.
use crate::fixture::encode_name;
use bu_http::h2::{self, hpack, Frame};
use bu_tls::fixture::{self, Site};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream, UdpSocket},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
    time::Duration,
};

const A: u16 = 1;
const NS: u16 = 2;
const CNAME: u16 = 5;
const SOA: u16 = 6;
const PTR: u16 = 12;
const MX: u16 = 15;
const TXT: u16 = 16;
const AAAA: u16 = 28;
const RRSIG: u16 = 46;
const TSIG: u16 = 250;
const IXFR: u16 = 251;
const AXFR: u16 = 252;
const ANY: u16 = 255;

/// EDNS option codes (RFC 6891 and the option's own RFC).
const NSID: u16 = 3;
const SUBNET: u16 = 8;
const EXPIRE: u16 = 9;
const COOKIE: u16 = 10;
const KEEPALIVE: u16 = 11;

type Row = (&'static str, u16, Vec<u8>);

fn wire(name: &str) -> Vec<u8> {
    encode_name(name.as_bytes()).unwrap_or_default()
}
fn numbers(words: &[u16]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}
fn soa() -> Vec<u8> {
    soa_of(2026122301)
}
fn soa_of(serial: u32) -> Vec<u8> {
    // The mailbox's first label has a dot in it.
    let mut data = [wire("ns1.test."), b"\x05ann.b".to_vec(), wire("test.")].concat();
    for n in [serial, 7200, 900, 1209600, 300] {
        data.extend(n.to_be_bytes());
    }
    data
}
/// RRSIG's fields up to the signature (RFC 4034 section 3.1).
fn signature(ty: u16) -> Vec<u8> {
    let mut data = numbers(&[ty, 13 << 8 | 2]);
    for n in [300u32, 1767225600, 1766620800] {
        data.extend(n.to_be_bytes());
    }
    data.extend(numbers(&[4711]));
    data.extend(wire("test."));
    data.extend((0..64).map(|n: u8| n.wrapping_mul(37)));
    data
}
/// An IPv4 address behind the well-known prefix (RFC 6052).
fn translated(v4: [u16; 2]) -> Vec<u8> {
    numbers(&[0x64, 0xff9b, 0, 0, 0, 0, v4[0], v4[1]])
}
fn rows() -> Vec<Row> {
    let v4 = |last: u8| vec![192, 0, 2, last];
    let v6 = |last: u16| {
        Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, last)
            .octets()
            .to_vec()
    };
    // The delegations come back here, through a name that is an address.
    let here = format!("{}.", Ipv4Addr::LOCALHOST);
    let key: Vec<u8> = (0..64).map(|n: u8| n.wrapping_mul(29)).collect();
    vec![
        (".", NS, wire(&here)),
        ("test.", SOA, soa()),
        ("test.", NS, wire("ns1.test.")),
        ("test.", NS, wire("ns2.test.")),
        ("test.", MX, [numbers(&[10]), wire("mail.test.")].concat()),
        ("test.", 48, [numbers(&[257]), vec![3, 13], key].concat()),
        (
            "test.",
            43,
            [numbers(&[4711]), vec![13, 2], (0..32).collect()].concat(),
        ),
        ("ns1.test.", A, v4(53)),
        ("ns2.test.", AAAA, v6(0x53)),
        ("www.test.", A, v4(1)),
        ("www.test.", A, v4(2)),
        ("www.test.", AAAA, v6(1)),
        ("mail.test.", A, v4(25)),
        ("alias.test.", CNAME, wire("www.test.")),
        (
            "text.test.",
            TXT,
            b"\x0bone \"two\" 3\x05\\ \xffab".to_vec(),
        ),
        (
            "_dns._udp.test.",
            33,
            [numbers(&[0, 5, 53]), wire("ns1.test.")].concat(),
        ),
        ("odd.test.", 65400, vec![1, 2, 3, 0xab, 0xcd]),
        (
            "cert.test.",
            52,
            [vec![3, 1, 1], (100..132).collect()].concat(),
        ),
        ("host.test.", 44, [vec![4, 2], (1..33).collect()].concat()),
        ("issue.test.", 257, b"\x00\x05issueca.test".to_vec()),
        (
            "phone.test.",
            35,
            [
                numbers(&[100, 50]),
                b"\x01u\x07E2U+sip\x18!^.*$!sip:info@www.test!".to_vec(),
                wire("."),
            ]
            .concat(),
        ),
        (
            "next.test.",
            47,
            [wire("ns1.test."), vec![0, 7, 0x62, 1, 0x80, 8, 0, 3, 0x80]].concat(),
        ),
        ("machine.test.", 13, b"\x05ARM64\x08Breenix!".to_vec()),
        ("zone.test.", NS, wire(&here)),
        ("zone.test.", NS, wire(&here)),
        ("zone.test.", SOA, soa()),
        // The addresses that tell the prefixes of DNS64 (RFC 7050).
        ("ipv4only.arpa.", AAAA, translated([0xc000, 170])),
        ("ipv4only.arpa.", AAAA, translated([0xc000, 171])),
        ("1.2.0.192.in-addr.arpa.", PTR, wire("www.test.")),
        (
            "1.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.8.b.d.0.1.0.0.2.ip6.arpa.",
            PTR,
            wire("www.test."),
        ),
    ]
}

type Options<'a> = Vec<(u16, &'a [u8])>;
struct Query<'a> {
    bytes: &'a [u8],
    name: Vec<u8>,
    /// The question's bytes, name and all.
    question: &'a [u8],
    ty: u16,
    class: u16,
    /// The OPT record: its version, its flags, and its options.
    edns: Option<(u8, u16, Options<'a>)>,
}
fn word(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}
impl<'a> Query<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        let mut at = 12;
        let (mut name, mut ty, mut class) = (Vec::new(), 0, 0);
        if word(bytes, 4)? == 1 {
            let (text, end, kind) = crate::dns::question(bytes)?;
            (name, ty, at) = (text, kind, end);
            class = word(bytes, end - 2)?;
        }
        let question = &bytes[12..at];
        let mut edns = None;
        // The root's name, then type, class, TTL, and length.
        if bytes.get(at) == Some(&0) && word(bytes, at + 1)? == 41 {
            let version = *bytes.get(at + 6)?;
            let flags = word(bytes, at + 7)?;
            let end = at + 11 + usize::from(word(bytes, at + 9)?);
            at += 11;
            let mut options = Vec::new();
            while at < end {
                let len = usize::from(word(bytes, at + 2)?);
                options.push((word(bytes, at)?, bytes.get(at + 4..at + 4 + len)?));
                at += 4 + len;
            }
            edns = Some((version, flags, options));
        }
        name.push(b'.');
        Some(Self {
            bytes,
            name,
            question,
            ty,
            class,
            edns,
        })
    }
}
#[derive(Default)]
struct Reply {
    /// The bits besides QR, the opcode, and RD.
    flags: u16,
    sections: [Vec<Vec<u8>>; 3],
}
fn record(name: &str, ty: u16, class: u16, ttl: u32, data: &[u8]) -> Vec<u8> {
    let mut out = wire(name);
    out.extend(numbers(&[ty, class]));
    out.extend(ttl.to_be_bytes());
    out.extend(numbers(&[data.len() as u16]));
    out.extend(data);
    out
}
fn text(data: &[u8]) -> Vec<u8> {
    let part = |part: &[u8]| [&[part.len() as u8], part].concat();
    data.chunks(200).flat_map(part).collect()
}
/// The options that answer the query's own.
fn options(q: &Query, asked: &[(u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for &(code, value) in asked {
        let answer = match code {
            NSID => b"one.test".to_vec(),
            SUBNET if value.len() >= 4 => [&value[..3], &[value[2]], &value[4..]].concat(),
            EXPIRE => 604800u32.to_be_bytes().to_vec(),
            KEEPALIVE => vec![0, 100],
            COOKIE if q.name.starts_with(b"cookie.") => {
                [&value[..value.len().min(8)], &[1, 2, 3, 4, 5, 6, 7, 8]].concat()
            }
            _ => continue,
        };
        out.extend(numbers(&[code, answer.len() as u16]));
        out.extend(answer);
    }
    if q.name == b"told.test." {
        // An extended error (RFC 8914).
        out.extend(b"\0\x0f\0\x07\0\x16stale");
    }
    out
}
/// How a query came.
#[derive(Default)]
struct Way {
    tcp: bool,
    /// What a proxy said ahead of it, outside TLS and inside.
    proxies: Vec<Vec<u8>>,
    /// The request that it came in, and the protocol of TLS.
    request: String,
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn answer(q: &Query, way: &Way) -> Reply {
    let tcp = way.tcp;
    let name = String::from_utf8_lossy(&q.name).into_owned();
    let secure = q.edns.as_ref().is_some_and(|e| e.1 & 0x8000 != 0);
    let mut r = Reply {
        flags: 0x480,
        ..Reply::default()
    };
    let rows = rows();
    if q.class == 3 {
        r.sections[0].push(record(&name, TXT, 3, 0, &text(b"one 1.0")));
        return r;
    }
    // `001e.c000.raw.test.` holds the bytes that its labels spell, as any type.
    if let Some(labels) = name.strip_suffix(".raw.test.") {
        let hex: Vec<u8> = labels.bytes().filter(|b| *b != b'.').collect();
        let digit = |b: u8| char::from(b).to_digit(16).unwrap_or(0) as u8;
        let data: Vec<u8> = hex
            .chunks(2)
            .map(|h| h.iter().fold(0, |n, b| n << 4 | digit(*b)))
            .collect();
        // An NSEC3 record's owner is a hash.
        let hashed = "0123456789abcdefghijklmnopqrstuv.test.";
        let owner = if q.ty == 50 { hashed } else { "raw.test." };
        r.sections[0].push(record(owner, q.ty, 1, 60, &data));
        return r;
    }
    match name.as_str() {
        "echo.test." => {
            let around = way.proxies.iter().map(|header| hex(header));
            let request = Some(way.request.clone()).filter(|text| !text.is_empty());
            let rows = around.chain(request).chain([hex(&q.bytes[2..])]);
            let row = |row: String| record(&name, TXT, 1, 0, &text(row.as_bytes()));
            r.sections[0].extend(rows.map(row));
            return r;
        }
        "failed.test." => r.flags = 0x82,
        "refused.test." => r.flags = 0x5,
        // The address is there, and the other questions get errors.
        "half.test." => match q.ty {
            A => r.sections[0].push(record(&name, A, 1, 60, &[192, 0, 2, 5])),
            AAAA => r.flags = 0x82,
            _ => r.flags = 0x5,
        },
        "long.test." => {
            if tcp {
                let row = |n: u8| record(&name, TXT, 1, 60, &text(&[b'a' + n; 60]));
                r.sections[0] = (0..12).map(row).collect();
            } else {
                r.flags |= 0x200
            }
        }
        // Over UDP, the last record that the header counts stops in its middle.
        "cut.test." => {
            let row = |n: u8| record(&name, TXT, 1, 60, &text(&[b'a' + n; 60]));
            r.sections[0] = (0..3).map(row).collect();
            if !tcp {
                r.flags |= 0x200;
                r.sections[0][2].truncate(40);
            }
        }
        // From a server that is no authority for the name, and names those.
        "cached.test." => {
            r.flags = 0x80;
            if q.ty == A {
                r.sections[0].push(record(&name, A, 1, 60, &[192, 0, 2, 7]));
            }
            let row = |row: &Row| record(row.0, row.1, 1, 86400, &row.2);
            let zone = rows
                .iter()
                .filter(|r| r.0 == "test." && matches!(r.1, NS | SOA));
            r.sections[1].extend(zone.map(row));
            let servers = rows.iter().filter(|r| r.0.starts_with("ns"));
            r.sections[2].extend(servers.map(row));
        }
        // The data's length passes the end of the message.
        "broken.test." => {
            let mut bad = record(&name, A, 1, 60, &[192, 0, 2, 9]);
            let at = bad.len() - 5;
            bad[at] = 40;
            r.sections[0] = vec![record(&name, A, 1, 60, &[192, 0, 2, 8]), bad];
        }
        // Two addresses, with another record between them.
        "mute.test." => {
            r.sections[0] = vec![
                record(&name, A, 1, 60, &[192, 0, 2, 7]),
                record(&name, TXT, 1, 60, &text(b"between")),
                record(&name, A, 1, 60, &[192, 0, 2, 8]),
            ]
        }
        // A server older than EDNS.
        "old.test." if q.edns.is_some() => r.flags = 1,
        // A name of other letters, whose mail goes to another.
        "xn--bcher-kva.test." => {
            let mail = [numbers(&[5]), wire("xn--mnchen-3ya.test.")].concat();
            r.sections[0].push(record(&name, MX, 1, 3600, &mail));
        }
        "told.test." | "cookie.test." => {
            r.sections[0].push(record(&name, A, 1, 60, &[192, 0, 2, 7]))
        }
        _ => {
            let known: Vec<&Row> = rows.iter().filter(|row| row.0 == name).collect();
            let mut target = name.as_str();
            if let Some(alias) = known.iter().find(|row| row.1 == CNAME && q.ty != CNAME) {
                r.sections[0].push(record(target, CNAME, 1, 300, &alias.2));
                target = "www.test.";
            }
            let wanted = |row: &&Row| row.0 == target && (row.1 == q.ty || q.ty == ANY);
            for row in rows.iter().filter(wanted) {
                r.sections[0].push(record(row.0, row.1, 1, 3600, &row.2));
            }
            if secure && !r.sections[0].is_empty() {
                r.flags |= 0x20;
                r.sections[0].push(record(target, RRSIG, 1, 3600, &signature(q.ty)));
            }
            if known.is_empty() {
                r.flags |= 3
            }
            if r.sections[0].is_empty() {
                r.sections[1].push(record("test.", SOA, 1, 300, &soa()));
            } else if q.ty == A {
                for row in rows.iter().filter(|row| row.0 == "test." && row.1 == NS) {
                    r.sections[1].push(record(row.0, NS, 1, 86400, &row.2));
                }
                for row in rows.iter().filter(|row| row.0.starts_with("ns")) {
                    r.sections[2].push(record(row.0, row.1, 1, 86400, &row.2));
                }
            }
        }
    }
    r
}
/// The TSIG record at the end of a query (RFC 8945): its key name and
/// algorithm, the time and the fudge, and the MAC with its length.
fn signed(q: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    if word(q, 10)? == 0 {
        return None;
    }
    let name = wire("key.test.");
    let start = q
        .windows(name.len() + 2)
        .rposition(|w| w[..name.len()] == name && w[name.len()..] == TSIG.to_be_bytes())?;
    let at = start + name.len() + 10;
    let algorithm = wire("hmac-sha256.");
    if !q.get(at..)?.starts_with(&algorithm) {
        return None;
    }
    let at = at + algorithm.len();
    let time = q.get(at..at + 8)?.to_vec();
    let mac = q
        .get(at + 8..at + 10 + usize::from(word(q, at + 8)?))?
        .to_vec();
    Some((algorithm, time, mac))
}
fn sign(out: &mut Vec<u8>, q: &[u8]) {
    let Some((algorithm, time, mac)) = signed(q) else {
        return;
    };
    let key = wire("key.test.");
    let class = [&numbers(&[ANY])[..], &[0; 4]].concat();
    let digest = bu_mac::hmac(
        "sha256",
        b"secret of the test",
        &[&mac, out, &key, &class, &algorithm, &time, &[0; 4]],
    );
    let mut data = [&algorithm[..], &time, &numbers(&[32]), &digest, &out[..2]].concat();
    data.extend([0; 4]);
    out.extend(
        [
            &key[..],
            &numbers(&[TSIG]),
            &class,
            &numbers(&[data.len() as u16]),
            &data,
        ]
        .concat(),
    );
    out[11] += 1;
}
fn reply(bytes: &[u8], way: &Way) -> Option<Vec<u8>> {
    let q = Query::read(bytes)?;
    let mut r = answer(&q, way);
    let mut opt = None;
    if let Some((version, flags, asked)) = &q.edns {
        let mut extended = 0;
        if *version > 0 {
            // BADVERS is 16: the OPT record carries its upper bits.
            extended = 1;
            r = Reply::default();
        }
        let data = options(&q, asked);
        let mut row = vec![0];
        row.extend(numbers(&[41, 1232]));
        // One name refuses even the version that it says it has.
        let known = if q.name == b"stubborn.test." {
            *version
        } else {
            0
        };
        row.extend([extended, known]);
        row.extend(numbers(&[flags & 0x8000, data.len() as u16]));
        row.extend(data);
        opt = Some(row).filter(|_| q.name != b"old.test.");
    }
    // One name's reply is about another name, and one's says nothing about it.
    let other = [&wire("next.test.")[..], &numbers(&[A, 1])].concat();
    let question = match &q.name[..] {
        b"other.test." => &other[..],
        b"mute.test." => &[],
        _ => q.question,
    };
    let questions = word(bytes, 4)?.min(question.len() as u16);
    r.sections[2].splice(0..0, opt);
    // One name's reply is to a query of another kind.
    let kept = if q.name == b"kind.test." {
        0x100
    } else {
        0x7900
    };
    let head = word(bytes, 2)? & kept | 0x8000 | r.flags;
    let mut out = bytes[..2].to_vec();
    out.extend(numbers(&[head, questions]));
    out.extend(numbers(&r.sections.each_ref().map(|s| s.len() as u16)));
    out.extend(question);
    out.extend(r.sections.concat().concat());
    sign(&mut out, bytes);
    Some(out)
}
/// All of `test.` between two copies of its SOA record (RFC 5936).
/// For IXFR it is the change since the serial number of the query's own SOA
/// record: www.test. moved from .9 to .1 (RFC 1995).
fn transfer(bytes: &[u8]) -> Option<Vec<u8>> {
    let q = Query::read(bytes)?;
    let first = record("test.", SOA, 1, 3600, &soa());
    let mut all = vec![first.clone()];
    if q.ty == IXFR {
        // Its name is a pointer, and the serial is the first of the five
        // numbers that end its data.
        let held = bytes.get(12 + q.question.len()..)?;
        let end = 12 + usize::from(word(held, 10)?);
        let serial = u32::from_be_bytes(*held.get(end.checked_sub(20)?..)?.first_chunk()?);
        all.push(record("test.", SOA, 1, 3600, &soa_of(serial)));
        all.push(record("www.test.", A, 1, 3600, &[192, 0, 2, 9]));
        all.push(first.clone());
        all.push(record("www.test.", A, 1, 3600, &[192, 0, 2, 1]));
    }
    for row in rows().into_iter().filter(|_| q.ty == AXFR) {
        if row.0.ends_with("test.") && row.1 != SOA && row.0 != "zone.test." {
            all.push(record(row.0, row.1, 1, 3600, &row.2))
        }
    }
    all.push(first);
    let mut out = bytes[..2].to_vec();
    out.extend(numbers(&[0x8480, 1, all.len() as u16, 0, 0]));
    out.extend(q.question);
    out.extend(all.concat());
    Some(out)
}
/// The header of version 2 of the PROXY protocol, whose first two bytes were read.
fn proxy(s: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut header = b"\r\n".to_vec();
    s.take(14).read_to_end(&mut header)?;
    let length = u64::from(word(&header, 14).ok_or(io::ErrorKind::UnexpectedEof)?);
    s.take(length).read_to_end(&mut header)?;
    Ok(header)
}
/// Answer the requests of RFC 8484 on a connection whose first two bytes were read.
fn requests(s: &mut (impl Read + Write), way: &mut Way) -> io::Result<()> {
    let mut rest = vec![0; h2::PREFACE.len() - 2];
    s.read_exact(&mut rest)?;
    let mut out = Vec::new();
    h2::frame(&mut out, h2::SETTINGS, 0, 0, &[]);
    s.write_all(&out)?;
    let mut decoder = hpack::Decoder::default();
    let mut body = Vec::new();
    loop {
        // The client leaves when it has its reply.
        let Ok(next) = Frame::read(s) else {
            return Ok(());
        };
        let mut out = Vec::new();
        match next.kind {
            h2::SETTINGS if next.flags & 1 == 0 => {
                h2::frame(&mut out, h2::SETTINGS, 1, 0, &[]);
            }
            h2::HEADERS => {
                let fields = decoder.decode(&h2::block(s, &next)?)?;
                let own = |name: &str| {
                    let field = fields.iter().find(|(n, _)| n == name.as_bytes());
                    field.map_or("-".into(), |(_, value)| String::from_utf8_lossy(value))
                };
                way.request += &format!("{} {}", own(":method"), own(":scheme"));
                let path = own(":path").into_owned();
                let (path, query) = path.split_once("?dns=").unwrap_or((&path, ""));
                way.request += &format!(" {path} {}", own("content-type"));
                // The other alphabet, without its padding (RFC 4648 section 5).
                let mut query = query.replace('-', "+").replace('_', "/");
                query.extend(std::iter::repeat_n('=', query.len().wrapping_neg() % 4));
                body = bu_http::auth::unbase64(query.as_bytes()).unwrap_or_default();
            }
            h2::DATA => body.extend(next.content()?),
            _ => continue,
        }
        if matches!(next.kind, h2::HEADERS | h2::DATA) && next.flags & h2::END != 0 {
            let reply = reply(&body, way).ok_or_else(|| io::Error::other("unreadable query"))?;
            let mut block = Vec::new();
            hpack::encode(&mut block, b":status", b"200");
            hpack::encode(&mut block, b"content-type", b"application/dns-message");
            hpack::encode(
                &mut block,
                b"content-length",
                reply.len().to_string().as_bytes(),
            );
            h2::headers(&mut out, next.stream, &block, false);
            h2::frame(&mut out, h2::DATA, h2::END, next.stream, &reply);
        }
        s.write_all(&out)?;
    }
}
fn stream(mut s: TcpStream) -> io::Result<bool> {
    let mut way = Way {
        tcp: true,
        ..Way::default()
    };
    let mut first = [0; 2];
    s.peek(&mut first)?;
    if first[0] == b'\r' {
        s.read_exact(&mut first)?;
        way.proxies.push(proxy(&mut s)?);
        s.peek(&mut first)?;
    }
    // A record of TLS that holds a part of the handshake (RFC 8446 section 5.1).
    if first[0] != 22 {
        return messages(s, way);
    }
    let mut site = Site::default();
    site.protocols = &[b"dot", b"h2"];
    match fixture::accept(s, &site) {
        Ok(s) => {
            let protocol = s.protocol.clone().unwrap_or_default();
            way.request = format!("TLS {} ", String::from_utf8_lossy(&protocol));
            messages(s, way)
        }
        // The client trusts no one.
        Err(_) => Ok(true),
    }
}
fn messages(mut s: impl Read + Write, mut way: Way) -> io::Result<bool> {
    let mut any = false;
    loop {
        let mut len = [0; 2];
        if s.read_exact(&mut len).is_err() {
            return Ok(any);
        }
        any = true;
        match &len {
            b"\r\n" => {
                way.proxies.push(proxy(&mut s)?);
                continue;
            }
            b"PR" => return requests(&mut s, &mut way).map(|()| true),
            _ => {}
        }
        let mut q = vec![0; usize::from(u16::from_be_bytes(len))];
        s.read_exact(&mut q)?;
        let whole = Query::read(&q).is_some_and(|q| matches!(q.ty, AXFR | IXFR));
        let reply = if whole { transfer(&q) } else { reply(&q, &way) };
        let reply = reply.ok_or_else(|| io::Error::other("unreadable query"))?;
        s.write_all(&(reply.len() as u16).to_be_bytes())?;
        s.write_all(&reply)?;
    }
}
fn datagrams(s: &UdpSocket, over: &AtomicBool) -> io::Result<()> {
    s.set_read_timeout(Some(Duration::from_millis(50)))?;
    let lost = AtomicUsize::new(0);
    let mut packet = [0; 4096];
    while !over.load(Ordering::Relaxed) {
        let Ok((n, client)) = s.recv_from(&mut packet) else {
            continue;
        };
        let mut q = &packet[..n];
        let mut way = Way::default();
        if q.starts_with(b"\r\n") {
            way.proxies.push(proxy(&mut &q[2..])?);
            q = &q[way.proxies[0].len()..];
        }
        let (name, ty) = Query::read(q).map(|q| (q.name, q.ty)).unwrap_or_default();
        // The first question is lost, or all of them.
        if name == b"silent.test."
            || name == b"lost.test." && lost.fetch_add(1, Ordering::Relaxed) == 0
        {
            continue;
        }
        let reply = if ty == IXFR {
            transfer(q)
        } else {
            reply(q, &way)
        };
        if let Some(reply) = reply {
            s.send_to(&reply, client)?;
        }
    }
    Ok(())
}
/// Answer on both transports until a connection brings no question.
/// The second UDP socket is IPv6's, on a host that has it.
pub fn serve(listener: TcpListener, sockets: Vec<UdpSocket>) -> io::Result<()> {
    let over = AtomicBool::new(false);
    thread::scope(|scope| {
        let over = &over;
        let start = |socket| scope.spawn(move || datagrams(socket, over));
        let workers: Vec<_> = sockets.iter().map(start).collect();
        let result = loop {
            let next = listener.accept().and_then(|(s, _)| {
                s.set_read_timeout(Some(super::TIME))?;
                s.set_write_timeout(Some(super::TIME))?;
                stream(s)
            });
            match next {
                Ok(true) => (),
                Ok(false) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        over.store(true, Ordering::Relaxed);
        for worker in workers {
            worker
                .join()
                .map_err(|_| io::Error::other("fixture panicked"))??;
        }
        result
    })
}
