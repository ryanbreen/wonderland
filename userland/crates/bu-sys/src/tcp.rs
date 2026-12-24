//! bind(2) before connect(2) for nc's source port. The standard library
//! can take ownership of a connected stream but cannot select its local port.
use crate::socket;
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    os::fd::AsFd,
    time::Duration,
};

#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub(crate) const IPV6: u8 = 10;
#[cfg(target_os = "macos")]
pub(crate) const IPV6: u8 = 30;
#[cfg(target_os = "freebsd")]
pub(crate) const IPV6: u8 = 28;

#[repr(align(4))]
pub(crate) struct Address(pub(crate) [u8; 28]);
impl Address {
    pub(crate) fn of(address: SocketAddr) -> Self {
        let mut bytes = [0; 28];
        let family = if address.is_ipv4() { 2 } else { IPV6 };
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        bytes[..2].copy_from_slice(&u16::from(family).to_ne_bytes());
        #[cfg(any(target_os = "freebsd", target_os = "macos"))]
        bytes[..2].copy_from_slice(&[if address.is_ipv4() { 16 } else { 28 }, family]);
        bytes[2..4].copy_from_slice(&address.port().to_be_bytes());
        match address {
            SocketAddr::V4(a) => bytes[4..8].copy_from_slice(&a.ip().octets()),
            SocketAddr::V6(a) => {
                bytes[4..8].copy_from_slice(&a.flowinfo().to_be_bytes());
                bytes[8..24].copy_from_slice(&a.ip().octets());
                bytes[24..].copy_from_slice(&a.scope_id().to_ne_bytes());
            }
        }
        Self(bytes)
    }
}
pub fn connect_bound(
    dest: SocketAddr,
    port: u16,
    timeout: Option<Duration>,
) -> io::Result<TcpStream> {
    let local = SocketAddr::new(
        if dest.is_ipv4() {
            Ipv4Addr::UNSPECIFIED.into()
        } else {
            Ipv6Addr::UNSPECIFIED.into()
        },
        port,
    );
    let fd = socket::create(dest, socket::Kind::Stream)?;
    socket::set_local(fd.as_fd(), local)?;
    socket::set_remote(fd.as_fd(), dest, timeout)?;
    let s = TcpStream::from(fd);
    s.set_read_timeout(timeout)?;
    s.set_write_timeout(timeout)?;
    Ok(s)
}
#[cfg(not(target_os = "breenix"))]
pub(crate) fn wait(s: &TcpStream, t: Duration) -> io::Result<()> {
    use std::os::fd::AsFd;
    let (r, w, _) = crate::terminal::poll_terminal(
        s.as_fd(),
        None,
        true,
        t.as_millis().min(i32::MAX as u128) as i32,
    )?;
    if !r && !w {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}
#[cfg(target_os = "breenix")]
pub(crate) fn wait(s: &TcpStream, t: Duration) -> io::Result<()> {
    use libbreenix::{
        io::{poll_events::POLLOUT, poll_ns, PollFd},
        Fd,
    };
    use std::os::fd::AsRawFd;
    let mut fds = [PollFd::new(Fd::from_raw(s.as_raw_fd() as u64), POLLOUT)];
    if poll_ns(&mut fds, Some(t.as_nanos().min(u64::MAX as u128) as u64))
        .map_err(crate::os_error)?
        == 0
    {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}
