//! What the network says about the datagrams a UDP socket sent: the error
//! queue of ip(7) and ipv6(7), read with recvmsg(2).
use super::{set, whole};
use crate::icmp6::{address, control_header, recvmsg, Header, Vector};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    os::fd::AsRawFd,
};

/// One entry of the queue: sock_extended_err, and what came with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trouble {
    /// ee_errno.
    pub errno: i32,
    /// This system refused the datagram, so that it went nowhere.
    pub local: bool,
    /// The type and the code of the ICMP or ICMPv6 message.
    pub kind: (u8, u8),
    /// The path MTU of a datagram that was too large.
    pub info: u32,
    /// Who reported it.
    pub from: Option<IpAddr>,
    /// The time to live, or hop limit, that the report arrived with.
    pub hops: Option<u8>,
    /// The port that the datagram was going to.
    pub port: u16,
}

/// Send only whole datagrams, whatever is known of the path, and keep what
/// comes back about them.
pub fn watch(socket: &UdpSocket) -> io::Result<()> {
    let six = socket.local_addr()?.is_ipv6();
    // IPV6_RECVERR and IPV6_RECVHOPLIMIT, or IP_RECVERR and IP_RECVTTL.
    let options = if six { [(41, 25), (41, 51)] } else { [(0, 11), (0, 12)] };
    for (level, option) in options {
        set(socket, (level, option, 1))?;
    }
    whole(socket, six)
}

/// Take the first entry of the queue. WouldBlock says that there is none.
pub fn trouble(socket: &UdpSocket) -> io::Result<Trouble> {
    let mut name = [0u32; 7];
    let mut control = [0u64; 64];
    // The start of the datagram, which the caller knows by its port.
    let mut data = [0u8; 64];
    let mut vector = Vector { base: data.as_mut_ptr(), len: data.len() };
    let mut header = Header {
        name: name.as_mut_ptr().cast(),
        name_len: 28,
        vectors: &mut vector,
        vectors_len: 1,
        control: control.as_mut_ptr(),
        control_len: size_of_val(&control),
        flags: 0,
    };
    // SAFETY: [A1 A10] the name, the vector, the data, and the control buffer are distinct live
    // buffers of the lengths given. The flags are MSG_ERRQUEUE and MSG_DONTWAIT.
    if unsafe { recvmsg(socket.as_raw_fd(), &mut header, 0x2040) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let control: Vec<u8> = control.into_iter().flat_map(u64::to_ne_bytes).take(header.control_len).collect();
    let mut found = read(&control);
    // sockaddr_in and sockaddr_in6 have the port in the same place.
    let [_, _, high, low] = name[0].to_ne_bytes();
    found.port = u16::from_be_bytes([high, low]);
    Ok(found)
}

fn read(mut control: &[u8]) -> Trouble {
    let mut found = Trouble::default();
    while let Some((length, level, kind)) = control_header(control) {
        let Some(data) = control.get(16..length) else {
            break;
        };
        let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
        match (level, kind) {
            (0, 2) | (41, 52) => found.hops = word(0).and_then(|hops| hops.try_into().ok()),
            (0, 11) | (41, 25) if data.len() >= 16 => {
                found.errno = word(0).unwrap_or(0) as i32;
                found.local = data[4] == 1;
                found.kind = (data[5], data[6]);
                found.info = word(8).unwrap_or(0);
                found.from = data.get(16..).and_then(offender);
            }
            _ => {}
        }
        control = control.get(length.next_multiple_of(8)..).unwrap_or_default();
    }
    found
}

/// The sockaddr of SO_EE_OFFENDER, which has the family AF_UNSPEC if the
/// report is this system's.
fn offender(bytes: &[u8]) -> Option<IpAddr> {
    if bytes.get(..2)? == 2u16.to_ne_bytes() {
        return Some(Ipv4Addr::from(*bytes.get(4..)?.first_chunk::<4>()?).into());
    }
    address(bytes.get(..28)?).map(|from| SocketAddr::V6(from).ip())
}

#[test]
fn an_entry_names_who_reported_it() {
    let record = |level: i32, kind: i32, data: &[u8]| {
        let mut bytes = (16 + data.len()).to_ne_bytes().to_vec();
        bytes.extend(level.to_ne_bytes());
        bytes.extend(kind.to_ne_bytes());
        bytes.extend(data);
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        bytes
    };
    let mut error = 90i32.to_ne_bytes().to_vec();
    error.extend([2, 3, 4, 0]);
    error.extend(1400u32.to_ne_bytes());
    error.extend([0; 4]);
    error.extend(2u16.to_ne_bytes());
    error.extend([0, 0, 192, 0, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut control = record(0, 2, &61i32.to_ne_bytes());
    control.extend(record(0, 11, &error));
    let expected = Trouble {
        errno: 90,
        local: false,
        kind: (3, 4),
        info: 1400,
        from: Some(Ipv4Addr::new(192, 0, 2, 1).into()),
        hops: Some(61),
        port: 0,
    };
    assert_eq!(read(&control), expected);
    // This system's own refusal has no sender.
    error[4] = 1;
    error[16..].fill(0);
    let local = read(&record(0, 11, &error));
    assert_eq!((local.local, local.from, local.info), (true, None, 1400));
}
