//! What QUIC and tracepath need of UDP sockets and the standard library lacks.
use crate::socket::set_bytes;
use std::{io, net::UdpSocket, os::fd::AsFd};

mod batch;
pub use batch::{send, tell_local, Inbox};
#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod trouble;
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub use trouble::{trouble, watch, Trouble};

fn set(socket: &UdpSocket, (level, option, value): (i32, i32, i32)) -> io::Result<()> {
    set_bytes(socket.as_fd(), level, option, &value.to_ne_bytes())
}

const LINUX: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

/// Send only whole datagrams, so that one that is too large for the path does
/// not arrive (RFC 9000 section 14). `six` tells that the socket is for IPv6.
pub fn whole(socket: &UdpSocket, six: bool) -> io::Result<()> {
    // IPPROTO_IP and IPPROTO_IPV6.
    let level = if six { 41 } else { 0 };
    // On Linux, IP_MTU_DISCOVER and IPV6_MTU_DISCOVER with IP_PMTUDISC_PROBE,
    // which leaves the size to the program too. Elsewhere, IP_DONTFRAG and
    // IPV6_DONTFRAG.
    let (option, value) = match (LINUX, six) {
        (true, false) => (10, 3),
        (true, true) => (23, 3),
        (false, true) => (62, 1),
        (false, false) if cfg!(target_os = "macos") => (28, 1),
        (false, false) => (67, 1),
    };
    set(socket, (level, option, value))
}
/// Have every report of a router end the wait of a connected socket. Without
/// this, Linux keeps those to itself that may pass, such as an unreachable host
/// (ip(7), IP_RECVERR). Other systems tell in any case. A kernel that lacks the
/// option leaves the caller with its time limit.
pub fn hear(socket: &UdpSocket) {
    if LINUX {
        let six = socket.local_addr().is_ok_and(|own| own.is_ipv6());
        // IPV6_RECVERR, or IP_RECVERR.
        let (level, option) = if six { (41, 25) } else { (0, 11) };
        let _ = set(socket, (level, option, 1));
    }
}
/// Ask for room for this many bytes in each direction, of which the system may
/// give less.
pub fn room(socket: &UdpSocket, bytes: i32) -> io::Result<()> {
    // SOL_SOCKET, SO_SNDBUF, and SO_RCVBUF.
    let (level, options) = if LINUX { (1, [7, 8]) } else { (0xffff, [0x1001, 0x1002]) };
    for option in options {
        set(socket, (level, option, bytes))?;
    }
    Ok(())
}

#[test]
fn options_are_known() {
    for (six, address) in [(false, "127.0.0.1:0"), (true, "[::1]:0")] {
        // A system without IPv6 has nothing to test there.
        let Ok(socket) = UdpSocket::bind(address) else {
            assert!(six);
            continue;
        };
        whole(&socket, six).unwrap();
        room(&socket, 1 << 16).unwrap();
    }
}
