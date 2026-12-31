//! What a router adds to an ICMP error (RFC 4884): the labels of an MPLS packet (RFC 4950), the
//! interface that the packet came in by (RFC 5837), and other objects.
use bu_inet::echo::checksum;
use std::{
    fmt::Write,
    net::{Ipv4Addr, Ipv6Addr},
};

/// The least that an error with extensions quotes of a packet.
const QUOTED: usize = 128;

/// The extensions in what follows the first `start` bytes of a packet that an error quotes. The
/// system does not say how long the quotation is. Mostly it has the least length, and otherwise the
/// checksum shows the place.
pub fn of(quote: &[u8], start: usize) -> Option<String> {
    let first = QUOTED.checked_sub(start)?;
    (first..quote.len()).step_by(4).find_map(|at| {
        let data = &quote[at..];
        let sum = *data.get(2..)?.first_chunk::<2>()?;
        // 0 stands for no checksum.
        let sound = if sum == [0; 2] { at == first } else { checksum(data) == 0 };
        (data[0] >> 4 == 2 && sound).then(|| objects(&data[4..]))?
    })
}

/// The objects in words, if they fill the data.
fn objects(mut data: &[u8]) -> Option<String> {
    let mut words = Vec::new();
    while !data.is_empty() {
        let (header, rest) = data.split_first_chunk::<4>()?;
        let length = usize::from(u16::from_be_bytes([header[0], header[1]]));
        if length % 4 != 0 {
            return None;
        }
        let value = rest.get(..length.checked_sub(4)?)?;
        words.push(object(header[2], header[3], value));
        data = &rest[value.len()..];
    }
    (!words.is_empty()).then(|| format!(" <{}>", words.join(";")))
}

fn object(class: u8, kind: u8, value: &[u8]) -> String {
    let known = match (class, kind) {
        (1, 1) => labels(value),
        (2, _) => interface(kind, value),
        _ => None,
    };
    known.unwrap_or_else(|| {
        let mut text = format!("{class}/{kind}:");
        for (at, byte) in value.iter().enumerate() {
            if at > 0 && at % 4 == 0 {
                text.push(',');
            }
            let _ = write!(text, "{byte:02x}");
        }
        text
    })
}

/// The stack of labels: 20 bits of label, 3 bits of use, the end of the stack, and the time to live.
fn labels(value: &[u8]) -> Option<String> {
    let (words, _) = value.as_chunks::<4>();
    let entry = |word: &[u8; 4]| {
        let n = u32::from_be_bytes(*word);
        format!("L={},E={},S={},T={}", n >> 12, n >> 9 & 7, n >> 8 & 1, n & 255)
    };
    let entries: Vec<_> = words.iter().map(entry).collect();
    (!entries.is_empty()).then(|| format!("MPLS:{}", entries.join("/")))
}

/// An interface: its number, its address, its name, and its MTU, each if a bit of `kind` says so.
fn interface(kind: u8, mut value: &[u8]) -> Option<String> {
    let mut take = |length: usize| {
        let (taken, rest) = value.split_at_checked(length)?;
        value = rest;
        Some(taken)
    };
    let mut parts: [Option<String>; 4] = Default::default();
    if kind & 8 != 0 {
        parts[0] = Some(u32::from_be_bytes(take(4)?.try_into().ok()?).to_string());
    }
    if kind & 4 != 0 {
        parts[1] = Some(match take(4)? {
            [0, 1, ..] => Ipv4Addr::from(<[u8; 4]>::try_from(take(4)?).ok()?).to_string(),
            [0, 2, ..] => Ipv6Addr::from(<[u8; 16]>::try_from(take(16)?).ok()?).to_string(),
            _ => return None,
        });
    }
    if kind & 2 != 0 {
        let length = Some(usize::from(*take(1)?.first()?)).filter(|length| length % 4 == 0)?;
        parts[2] = Some(quoted(take(length.checked_sub(1)?)?));
    }
    if kind & 1 != 0 {
        parts[3] = Some(format!("mtu={}", u32::from_be_bytes(take(4)?.try_into().ok()?)));
    }
    let words: Vec<_> = parts.into_iter().flatten().collect();
    let role = ["INC", "SUB", "OUT", "NXT"][usize::from(kind >> 6)];
    Some(format!("{role}:{}", words.join(",")))
}

/// A name for a terminal. What is not a plain character has its number after a percent sign.
fn quoted(name: &[u8]) -> String {
    let mut text = String::from("\"");
    for byte in name.iter().take_while(|byte| **byte != 0) {
        if byte.is_ascii_graphic() && !matches!(byte, b'"' | b'%') {
            text.push(char::from(*byte));
        } else {
            let _ = write!(text, "%{byte:02X}");
        }
    }
    text + "\""
}
