//! What goes out, and what the answers say.
use bu_inet::echo::checksum;
use crate::options::{Tcp, FLAGS};
use bu_sys::icmp6::Trouble;
use std::net::IpAddr;

/// The end of a trace, and what follows the time, for an ICMP error (RFC 792, RFC 1812 section
/// 5.2.7.1, and RFC 4443). A time that was exceeded says that the packet is on its way.
pub fn meaning(six: bool, error: &Trouble) -> (bool, String) {
    let (kind, code) = (error.kind, error.code);
    let mark = match (six, kind, code) {
        (false, 11, _) | (true, 3, _) => return (false, String::new()),
        // The port that nobody listens to is the host's own answer.
        (false, 3, 3) | (true, 1, 4) => String::new(),
        (false, 3, 0) | (true, 1, 0) => " !N".into(),
        (false, 3, 1) | (true, 1, 3) => " !H".into(),
        (false, 3, 2) => " !P".into(),
        (false, 3, 4) | (true, 2, _) => format!(" !F-{}", error.info),
        (false, 3, 5) => " !S".into(),
        (false, 3, 9 | 10 | 13) | (true, 1, 1) => " !X".into(),
        (false, 3, 14) => " !V".into(),
        (false, 3, 15) => " !C".into(),
        (false, 3, _) | (true, 1, _) => format!(" !<{code}>"),
        _ => format!(" !<{kind}-{code}>"),
    };
    (true, mark)
}

/// Whether an error is about a packet that was too big for a link, and the size that fits.
pub fn too_big(six: bool, error: &Trouble) -> Option<usize> {
    let big = matches!((six, error.kind, error.code), (false, 3, 4) | (true, 2, _));
    (big && error.info > 0).then_some(error.info as usize)
}

/// An echo request of this many bytes. The kernel fills in the checksum of ICMPv6.
pub fn echo(six: bool, id: u16, sequence: u16, size: usize) -> Vec<u8> {
    let mut data = vec![if six { 128 } else { 8 }, 0, 0, 0];
    data.extend(id.to_be_bytes());
    data.extend(sequence.to_be_bytes());
    data.extend((8..size).map(|at| at as u8));
    if !six {
        let sum = checksum(&data);
        data[2..4].copy_from_slice(&sum.to_be_bytes());
    }
    data
}

/// The largest TCP segment that a packet of 1500 bytes holds.
pub fn largest(six: bool) -> u16 {
    if six { 1440 } else { 1460 }
}

/// A segment without data (RFC 9293), with the options that `tcp` asks for: the largest segment,
/// selective acknowledgment (RFC 2018), a time stamp and the scale of the window (RFC 7323), and
/// the request for a cookie (RFC 7413).
pub fn segment(own: IpAddr, target: IpAddr, ports: (u16, u16), sequence: u32, tcp: &Tcp) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend(ports.0.to_be_bytes());
    data.extend(ports.1.to_be_bytes());
    data.extend(sequence.to_be_bytes());
    // No acknowledgment, and no length and no checksum yet.
    data.extend([0, 0, 0, 0, 0, tcp.flags]);
    data.extend(u16::to_be_bytes(64240));
    data.extend([0; 4]);
    if let Some(size) = tcp.largest {
        let size = if size == 0 { largest(own.is_ipv6()) } else { size };
        data.extend([2, 4]);
        data.extend(size.to_be_bytes());
    }
    // A 1 does nothing. It fills up a word.
    match (tcp.sack, tcp.times) {
        (true, true) => data.extend([4, 2]),
        (true, false) => data.extend([1, 1, 4, 2]),
        (false, true) => data.extend([1, 1]),
        (false, false) => {}
    }
    if tcp.times {
        data.extend([8, 10]);
        data.extend(sequence.to_be_bytes());
        data.extend([0; 4]);
    }
    if tcp.scale {
        data.extend([1, 3, 3, 7]);
    }
    if tcp.fast {
        data.extend([34, 2, 1, 1]);
    }
    data[12] = (data.len() / 4 << 4) as u8;
    let sum = sum(own, target, 6, &data);
    data[16..18].copy_from_slice(&sum.to_be_bytes());
    data
}

/// The size of the DCCP packet that `request` makes.
pub const REQUEST: usize = 20;

/// The packet that opens a DCCP connection (RFC 4340, sections 5.1 and 6.1): its type is 0, and the
/// sequence number has 48 bits.
pub fn request(own: IpAddr, target: IpAddr, ports: (u16, u16), sequence: u32, service: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity(REQUEST);
    data.extend(ports.0.to_be_bytes());
    data.extend(ports.1.to_be_bytes());
    // The words of the header, and the bit for a long sequence number.
    data.extend([(REQUEST / 4) as u8, 0, 0, 0, 1, 0, 0, 0]);
    data.extend(sequence.to_be_bytes());
    data.extend(service.to_be_bytes());
    let sum = sum(own, target, 33, &data);
    data[6..8].copy_from_slice(&sum.to_be_bytes());
    data
}

/// Which request with one of these sequence numbers starts as DATA, by its checksum. Only the
/// numbers on both sides of 0 have the same one, and the last is the one on the way.
pub fn request_of(
    data: &[u8],
    (own, target): (IpAddr, IpAddr),
    ports: (u16, u16),
    numbers: impl Iterator<Item = u32>,
    service: u32,
) -> Option<usize> {
    let start = data.get(..8)?;
    let same = |number| request(own, target, ports, number, service)[..8] == *start;
    numbers.enumerate().filter(|(_, number)| same(*number)).last().map(|(at, _)| at)
}

/// The checksum of a packet, which covers the addresses, the protocol, and the length too.
fn sum(own: IpAddr, target: IpAddr, protocol: u8, data: &[u8]) -> u16 {
    let mut covered = Vec::new();
    for address in [own, target] {
        match address {
            IpAddr::V4(ip) => covered.extend(ip.octets()),
            IpAddr::V6(ip) => covered.extend(ip.octets()),
        }
    }
    covered.extend([0, protocol]);
    covered.extend((data.len() as u16).to_be_bytes());
    covered.extend(data);
    checksum(&covered)
}

fn word(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn long(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

/// The sequence number of a TCP or DCCP header.
pub fn sequence(data: &[u8], dccp: bool) -> Option<u32> {
    long(data, if dccp { 12 } else { 4 })
}

/// The first two numbers of a UDP or TCP header, which are its ports.
pub fn ports(data: &[u8]) -> Option<(u16, u16)> {
    Some((word(data, 0)?, word(data, 2)?))
}

/// The identifier and the sequence number of an echo message, of a request or of a reply.
pub fn echoed(data: &[u8], six: bool, reply: bool) -> Option<(u16, u16)> {
    let kind = match (six, reply) {
        (false, false) => 8,
        (false, true) => 0,
        (true, false) => 128,
        (true, true) => 129,
    };
    (data.first() == Some(&kind)).then_some((word(data, 4)?, word(data, 6)?))
}

/// The ports of a segment that answers one of ours, ours first, and the sequence number of ours,
/// which had these flags. A reset of a segment with ACK has no number of ours to give.
pub fn acknowledged(data: &[u8], flags: u8) -> Option<((u16, u16), Option<u32>)> {
    const RST: u8 = 4;
    const ACK: u8 = 16;
    let (from, to) = ports(data)?;
    let own = *data.get(13)?;
    // SYN and FIN count as a byte each.
    let taken = u32::from(flags & 1) + u32::from(flags >> 1 & 1);
    let number = long(data, 8)?.wrapping_sub(taken);
    (own & (RST | ACK) != 0).then_some(((to, from), (own & ACK != 0).then_some(number)))
}

/// The same for a DCCP packet: a response or a reset (RFC 4340, sections 5.1 and 5.3).
pub fn accepted(data: &[u8]) -> Option<((u16, u16), Option<u32>)> {
    let (from, to) = ports(data)?;
    let kind = *data.get(8)?;
    let known = kind & 1 != 0 && matches!(kind >> 1 & 15, 1 | 7);
    known.then_some(((to, from), Some(long(data, 20)?)))
}

/// The options of a TCP header, with their kinds.
fn options(data: &[u8]) -> Vec<(u8, &[u8])> {
    let end = data.get(12).map_or(0, |b| usize::from(b >> 4) * 4).min(data.len());
    let mut rest = data.get(20..end).unwrap_or_default();
    let mut found = Vec::new();
    while let [kind, tail @ ..] = rest {
        match (kind, tail) {
            (0, _) => break,
            (1, _) => rest = tail,
            (_, [length, ..]) if *length >= 2 && usize::from(*length) <= rest.len() => {
                found.push((*kind, &rest[2..usize::from(*length)]));
                rest = &rest[usize::from(*length)..];
            }
            _ => break,
        }
    }
    found
}

/// The largest segment that a TCP header names.
pub fn largest_of(data: &[u8]) -> Option<u16> {
    options(data).iter().find(|(kind, _)| *kind == 2).and_then(|(_, value)| word(value, 0))
}

/// The flags and options of a segment, in words.
pub fn described(data: &[u8]) -> String {
    let flags = data.get(13).copied().unwrap_or(0);
    let mut words: Vec<String> = (0..8)
        .filter(|bit| flags >> bit & 1 != 0)
        .map(|bit| FLAGS[bit].to_string())
        .collect();
    words.extend(options(data).iter().filter_map(|(kind, value)| {
        Some(match kind {
            2 => format!("mss={}", word(value, 0)?),
            3 => "window_scaling".into(),
            4 => "sack".into(),
            8 => "timestamps".into(),
            34 => "fastopen".into(),
            _ => return None,
        })
    }));
    format!(" <{}>", words.join(","))
}

/// The time to live that a system starts with is 64, 128, or 255, so what is left of it tells the
/// hops that an answer took.
pub fn hops_back(left: u8) -> u16 {
    let start = match left {
        0..=64 => 64,
        65..=128 => 128,
        _ => 255,
    };
    start - u16::from(left) + 1
}
