//! What ping, traceroute, and clockdiff share: hosts, checksums, the packets
//! that errors quote, and the time that an answer took.
use bu_sys::icmp6::Trouble;
use std::{
    ffi::OsStr,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::{Duration, Instant, SystemTime},
};

#[cfg(test)]
mod tests;
pub mod timestamp;

pub fn destination(host: &OsStr) -> io::Result<Ipv4Addr> {
    named(host).map(|(_, ip)| ip)
}
/// The canonical name of a host, and its first IPv4 address.
pub fn named(host: &OsStr) -> io::Result<(Vec<u8>, Ipv4Addr)> {
    let (name, found) = crate::named_endpoints(host.as_encoded_bytes(), 0, crate::Family::V4)?;
    let ip = found.iter().find_map(|a| match a {
        SocketAddr::V4(v) => Some(*v.ip()),
        _ => None,
    });
    ip.map(|ip| (name, ip))
        .ok_or_else(|| io::Error::other("no IPv4 address"))
}

fn word(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

/// The Internet checksum (RFC 1071).
pub fn checksum(b: &[u8]) -> u16 {
    let mut sum: u32 = b
        .chunks(2)
        .map(|w| u32::from(u16::from_be_bytes([w[0], w.get(1).copied().unwrap_or(0)])))
        .sum();
    while sum > 65535 {
        sum = (sum & 65535) + (sum >> 16);
    }
    !(sum as u16)
}

/// The error that an ICMP message holds, and the protocol and the data of the
/// packet that it quotes, from the header after IP's on (RFC 792 and RFC 4443).
pub fn quoted(data: &[u8], six: bool) -> Option<(Trouble, u8, &[u8])> {
    let (header, packet) = data.split_first_chunk::<8>()?;
    let (protocol, target, length) = if six {
        let target = IpAddr::from(*packet.get(24..)?.first_chunk::<16>()?);
        (packet[6], target, 40)
    } else {
        let target = IpAddr::from(*packet.get(16..)?.first_chunk::<4>()?);
        (packet[9], target, usize::from(packet[0] & 15) * 4)
    };
    let info = match (six, header[0]) {
        (false, 3) => word(header, 6).into(),
        (false, _) => header[4].into(),
        (true, _) => u32::from_be_bytes([header[4], header[5], header[6], header[7]]),
    };
    let error = Trouble {
        target,
        kind: header[0],
        code: header[1],
        info,
    };
    Some((error, protocol, packet.get(length..)?))
}

/// A realtime kernel stamp includes no scheduler delay. Bound it by
/// elapsed monotonic time in case the wall clock changed in flight.
#[derive(Clone, Copy)]
pub struct Sent(Instant, SystemTime);
impl Sent {
    pub fn now() -> Self {
        Self(Instant::now(), SystemTime::now())
    }
    /// The time of day of the send.
    pub fn wall(self) -> SystemTime {
        self.1
    }
    pub fn elapsed(self, arrival: Option<SystemTime>) -> Duration {
        let elapsed = self.0.elapsed();
        arrival
            .and_then(|t| t.duration_since(self.1).ok())
            .filter(|t| *t <= elapsed)
            .unwrap_or(elapsed)
    }
}
