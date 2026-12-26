//! AF_INET datagram descriptors and Linux recvmsg(2) ancillary data.
//! The caller owns the packet storage. No pointers escape a syscall.
use crate::{numbers::open_socket, socket::set_bytes};
use std::{io, net::UdpSocket, os::fd::AsFd};

/// Timestamp messages require a raw IPv4 ICMP socket.
pub fn timestamp_socket(options: &[u8]) -> io::Result<UdpSocket> {
    // AF_INET, SOCK_RAW, and IPPROTO_ICMP.
    let sock = UdpSocket::from(open_socket(2, 3, 1)?);
    if !options.is_empty() {
        let opt = if cfg!(any(target_os = "linux", target_os = "breenix")) {
            4
        } else {
            1
        };
        // IP_OPTIONS.
        set_bytes(sock.as_fd(), 0, opt, options)?;
    }
    Ok(sock)
}

/// Prefer an echo-only socket. A privileged caller can still use ICMP
/// when the system has disabled echo sockets via ping_group_range.
pub fn open() -> io::Result<(UdpSocket, bool)> {
    // AF_INET and IPPROTO_ICMP.
    let create = |kind| open_socket(2, kind, 1).map(UdpSocket::from);
    match create(2) {
        Ok(s) => Ok((s, false)),
        Err(e)
            if e.kind() == io::ErrorKind::PermissionDenied
                || matches!(e.raw_os_error(), Some(43 | 93)) =>
        {
            create(3).map(|s| (s, true))
        }
        Err(e) => Err(e),
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub mod queue {
    use std::{
        io,
        net::{Ipv4Addr, SocketAddrV4, UdpSocket},
        os::fd::{AsFd, AsRawFd},
    };

    use crate::icmp6::{recvmsg, Header, Vector};

    pub fn enable(socket: &UdpSocket) -> io::Result<()> {
        // IP_RECVERR, IP_RECVTTL, and SO_TIMESTAMP.
        for (level, option) in [(0, 11), (0, 12), (1, 29)] {
            super::set_bytes(socket.as_fd(), level, option, &1i32.to_ne_bytes())?;
        }
        Ok(())
    }

    pub struct Message {
        pub from: SocketAddrV4,
        pub size: usize,
        pub control: Vec<u8>,
    }
    pub fn receive(socket: &UdpSocket, data: &mut [u8], errors: bool) -> io::Result<Message> {
        let mut name = [0u32; 4];
        let mut ancillary = [0u64; 32];
        let mut iov = Vector {
            base: data.as_mut_ptr(),
            len: data.len(),
        };
        let mut msg = Header {
            name: name.as_mut_ptr().cast(),
            name_len: 16,
            vectors: &mut iov,
            vectors_len: 1,
            control: ancillary.as_mut_ptr(),
            control_len: size_of_val(&ancillary),
            flags: 0,
        };
        let flags = 0x40 | if errors { 0x2000 } else { 0 }; // MSG_DONTWAIT | MSG_ERRQUEUE
                                                            // SAFETY: [A1 A10] name, iovec, data,
                                                            // and control are distinct live
                                                            // writable buffers.
        let n = unsafe { recvmsg(socket.as_raw_fd(), &mut msg, flags) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if msg.flags & (8 | 32) != 0
            || msg.name_len != 16
            || n as usize > data.len()
            || msg.control_len > size_of_val(&ancillary)
            || name[0] as u16 != 2
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "incomplete IPv4 message",
            ));
        }
        let from = SocketAddrV4::new(
            Ipv4Addr::from(name[1].to_ne_bytes()),
            u16::from_be((name[0] >> 16) as u16),
        );
        let control = ancillary
            .into_iter()
            .flat_map(u64::to_ne_bytes)
            .take(msg.control_len)
            .collect();
        Ok(Message {
            from,
            size: n as usize,
            control,
        })
    }
}
