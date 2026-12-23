//! Datagram sockets that share a port. A server can connect one to a peer and
//! give it to a program, while the next one takes everybody else's datagrams.
//! Std binds as it creates a socket, so it cannot set the option in between.
use crate::tcp::{Address, IPV6};
use std::{
    io,
    net::{SocketAddr, UdpSocket},
    os::fd::{AsRawFd, FromRawFd},
};

// Levels and options from the libc crate. Linux and Breenix allow a second
// bind to a datagram port with SO_REUSEADDR, and the BSDs with SO_REUSEPORT.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const SHARE: (i32, i32) = (1, 2);
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
const SHARE: (i32, i32) = (0xffff, 0x200);

/// Bind a datagram socket to an address that other such sockets may have too.
pub fn shared(addr: SocketAddr) -> io::Result<UdpSocket> {
    // SAFETY: the signatures follow socket(2), setsockopt(2), and bind(2),
    // with the option and the address passed as bytes.
    unsafe extern "C" {
        fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
        fn setsockopt(fd: i32, level: i32, opt: i32, ptr: *const std::ffi::c_void, len: u32)
            -> i32;
        fn bind(fd: i32, addr: *const u8, len: u32) -> i32;
    }
    const DATAGRAM: i32 = 2;
    let (_, local, len) = Address::pair(addr, 0);
    let family = if addr.is_ipv4() { 2 } else { i32::from(IPV6) };
    // SAFETY: socket takes scalar arguments and returns a new descriptor.
    let fd = unsafe { socket(family, DATAGRAM, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the fresh datagram socket has no other owner.
    let sock = unsafe { UdpSocket::from_raw_fd(fd) };
    crate::launch::inherit(sock.as_raw_fd(), true)?;
    let on = 1i32.to_ne_bytes();
    // SAFETY: setsockopt reads four live bytes, the size of the option.
    if unsafe { setsockopt(fd, SHARE.0, SHARE.1, on.as_ptr().cast(), 4) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the address buffer is aligned, holds len bytes, and is live.
    if unsafe { bind(fd, local.0.as_ptr(), len) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(sock)
}

#[test]
fn a_connected_socket_takes_only_its_peer() -> io::Result<()> {
    use std::{net::Ipv4Addr, time::Duration};
    let any = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let first = shared(any)?;
    let addr = first.local_addr()?;
    let [near, far] = [UdpSocket::bind(any)?, UdpSocket::bind(any)?];
    near.send_to(b"one", addr)?;
    let mut bytes = [0; 8];
    let (_, peer) = first.peek_from(&mut bytes)?;
    let second = shared(addr)?;
    first.connect(peer)?;
    near.send_to(b"two", addr)?;
    far.send_to(b"three", addr)?;
    for (sock, text) in [(&first, "one"), (&first, "two"), (&second, "three")] {
        sock.set_read_timeout(Some(Duration::from_secs(5)))?;
        let (n, _) = sock.recv_from(&mut bytes)?;
        assert_eq!(&bytes[..n], text.as_bytes());
    }
    Ok(())
}
