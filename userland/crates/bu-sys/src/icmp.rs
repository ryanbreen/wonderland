//! AF_INET sockets for ICMP that the caller reads and writes with std's calls.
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
