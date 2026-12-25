//! Options of UDP sockets that QUIC and tracepath need and the standard library
//! lacks.
use std::{io, net::UdpSocket, os::fd::AsRawFd};

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod trouble;
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub use trouble::{trouble, watch, Trouble};

// SAFETY: setsockopt(2) takes a descriptor, a level, an option name, and a
// pointer to the option's len bytes, which it only reads.
unsafe extern "C" {
    fn setsockopt(fd: i32, level: i32, opt: i32, ptr: *const std::ffi::c_void, len: u32) -> i32;
}
fn set(socket: &UdpSocket, (level, option, value): (i32, i32, i32)) -> io::Result<()> {
    let value = &raw const value;
    // SAFETY: the socket is open, and the option is one of those below, which
    // all take an int that lives until the call returns.
    if unsafe { setsockopt(socket.as_raw_fd(), level, option, value.cast(), 4) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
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
