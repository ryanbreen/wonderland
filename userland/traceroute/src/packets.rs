//! What goes out, and what the answers say.
use bu_inet::echo::checksum;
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

/// The size of the TCP segment that `opening` makes.
pub const SEGMENT: usize = 40;

/// The segment that opens a connection (RFC 9293), with the options that systems send: the
/// largest segment, selective acknowledgment, a time stamp, and the scale of the window.
pub fn opening(own: IpAddr, target: IpAddr, ports: (u16, u16), sequence: u32) -> Vec<u8> {
    let largest: u16 = if own.is_ipv6() { 1440 } else { 1460 };
    let mut data = Vec::with_capacity(SEGMENT);
    data.extend(ports.0.to_be_bytes());
    data.extend(ports.1.to_be_bytes());
    data.extend(sequence.to_be_bytes());
    // No acknowledgment. The header has ten words, and the flag is SYN. No checksum yet.
    data.extend([0, 0, 0, 0, 10 << 4, 2]);
    data.extend(u16::to_be_bytes(64240));
    data.extend([0; 4]);
    data.extend([2, 4]);
    data.extend(largest.to_be_bytes());
    data.extend([4, 2, 8, 10]);
    data.extend(sequence.to_be_bytes());
    data.extend([0, 0, 0, 0, 1, 3, 3, 7]);
    // The checksum covers the addresses, the protocol, and the length too.
    let mut covered = Vec::new();
    for address in [own, target] {
        match address {
            IpAddr::V4(ip) => covered.extend(ip.octets()),
            IpAddr::V6(ip) => covered.extend(ip.octets()),
        }
    }
    covered.extend([0, 6, 0, SEGMENT as u8]);
    covered.extend(&data);
    let sum = checksum(&covered);
    data[16..18].copy_from_slice(&sum.to_be_bytes());
    data
}

fn word(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

/// The sequence number of a TCP header.
pub fn sequence(data: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(4..)?.first_chunk()?))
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

/// The ports of a segment that answers one of ours, ours first, and the sequence number that it
/// acknowledges.
pub fn acknowledged(data: &[u8]) -> Option<((u16, u16), u32)> {
    let (from, to) = ports(data)?;
    let number = u32::from_be_bytes(*data.get(8..)?.first_chunk()?);
    // The flag ACK.
    (data.get(13)? & 16 != 0).then_some(((to, from), number.wrapping_sub(1)))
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
