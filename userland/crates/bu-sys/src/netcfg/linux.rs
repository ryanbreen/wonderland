//! Linux backend: ioctl(2) on a datagram socket, and a NETLINK_ROUTE socket
//! for each route change.
use crate::icmp6::{control_header, recvmsg, Header, Vector};
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

extern "C" {
    fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
    #[link_name = "ioctl"]
    fn c_ioctl(fd: i32, request: usize, ...) -> i32;
    fn sendto(fd: i32, buf: *const u8, len: usize, flags: i32, to: *const u32, tolen: u32)
        -> isize;
    fn recvfrom(
        fd: i32,
        buf: *mut u8,
        len: usize,
        flags: i32,
        from: *mut u32,
        fromlen: *mut u32,
    ) -> isize;
    fn bind(fd: i32, addr: *const u8, len: u32) -> i32;
    fn setsockopt(
        fd: i32,
        level: i32,
        name: i32,
        value: *const std::ffi::c_void,
        length: u32,
    ) -> i32;
}

const AF_INET: i32 = 2;
const AF_INET6: i32 = 10;
const AF_NETLINK: i32 = 16;
const SOCK_DGRAM: i32 = 2;
const SOCK_RAW: i32 = 3;
const SOCK_CLOEXEC: i32 = 0x80000;
const NETLINK_ROUTE: i32 = 0;
const SOL_NETLINK: i32 = 270;
const NETLINK_ADD_MEMBERSHIP: i32 = 1;
const NETLINK_LISTEN_ALL_NSID: i32 = 8;
const NETLINK_CAP_ACK: i32 = 10;
const NETLINK_EXT_ACK: i32 = 11;
const NETLINK_GET_STRICT_CHK: i32 = 12;
const MSG_TRUNC: i32 = 0x20;
const ENOBUFS: i32 = 105;

fn open(domain: i32, kind: i32, protocol: i32) -> Result<OwnedFd> {
    // SAFETY: socket(2) takes scalar arguments only.
    let fd = unsafe { socket(domain, kind | SOCK_CLOEXEC, protocol) };
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: socket(2) returned a new descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// The caller passes one of the requests that mod.rs admits, each of which
/// reads and writes at most the record it names: an ifreq, an in6_ifreq, an
/// in6_rtmsg, an arpreq, or an rtentry or ifconf whose pointer mod.rs has set.
pub fn ioctl(family: super::Family, request: u32, record: &mut [u8]) -> Result<()> {
    let domain = match family {
        super::Family::Inet => AF_INET,
        super::Family::Inet6 => AF_INET6,
    };
    let socket = open(domain, SOCK_DGRAM, 0)?;
    // SAFETY: the record is exclusive, writable, and at least as large as the
    // structure the request names, and it outlives this synchronous call.
    if unsafe { c_ioctl(socket.as_raw_fd(), request as usize, record.as_mut_ptr()) } < 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

pub fn rtnetlink(request: &[u8]) -> Result<Vec<u8>> {
    let socket = open(AF_NETLINK, SOCK_RAW, NETLINK_ROUTE)?;
    let fd = socket.as_raw_fd();
    // struct sockaddr_nl on a little-endian host: family 16 and its padding,
    // port 0 (the kernel), and no groups.
    let kernel = [AF_NETLINK as u32, 0, 0];
    // SAFETY: the request and the 12-byte sockaddr_nl are readable for this call.
    if unsafe { sendto(fd, request.as_ptr(), request.len(), 0, kernel.as_ptr(), 12) } < 0 {
        return Err(Error::last_os_error());
    }
    let mut reply = vec![0; 512];
    let mut from = [0u32; 3];
    let mut length = 12;
    // SAFETY: the reply buffer and the sockaddr_nl are writable for the
    // sizes given, and length holds the latter's size.
    let n = unsafe {
        recvfrom(
            fd,
            reply.as_mut_ptr(),
            reply.len(),
            0,
            from.as_mut_ptr(),
            &mut length,
        )
    };
    if n < 0 {
        return Err(Error::last_os_error());
    }
    if length != 12 || from != kernel {
        return Err(ErrorKind::InvalidData.into());
    }
    reply.truncate(n as usize);
    Ok(reply)
}

/// Hands each datagram of an answer on, and returns whether it was the last.
type Take<'a> = &'a mut dyn FnMut(&[u8]) -> Result<bool>;

pub fn netlink(protocol: i32, request: &[u8], take: Take) -> Result<()> {
    let socket = open(AF_NETLINK, SOCK_RAW, protocol)?;
    let fd = socket.as_raw_fd();
    // Ask for the kernel's own words with an error, and for no copy of the
    // request, and for a dump that heeds the filter in its request. A kernel
    // without any of them still answers.
    let on = 1i32;
    for option in [NETLINK_EXT_ACK, NETLINK_CAP_ACK, NETLINK_GET_STRICT_CHK] {
        // SAFETY: the option value is one readable int for this call.
        unsafe { setsockopt(fd, SOL_NETLINK, option, (&raw const on).cast(), 4) };
    }
    // struct sockaddr_nl, as in rtnetlink above.
    let kernel = [AF_NETLINK as u32, 0, 0];
    // SAFETY: the request and the 12-byte sockaddr_nl are readable for this call.
    if unsafe { sendto(fd, request.as_ptr(), request.len(), 0, kernel.as_ptr(), 12) } < 0 {
        return Err(Error::last_os_error());
    }
    let mut datagram = vec![0; DATAGRAM];
    loop {
        let (received, _) = receive(&socket, &mut datagram)?;
        if received.is_empty() || take(received)? {
            return Ok(());
        }
    }
}

/// The most one datagram from the kernel holds.
const DATAGRAM: usize = 1 << 18;
/// Wait for the kernel's next datagram on a netlink(7) socket, and return with
/// it the number of the network namespace that it is of, when that is another.
fn receive<'a>(socket: &OwnedFd, datagram: &'a mut [u8]) -> Result<(&'a [u8], Option<u32>)> {
    loop {
        let mut from = [0u32; 3];
        let mut control = [0u64; 8];
        let mut vector = Vector {
            base: datagram.as_mut_ptr(),
            len: datagram.len(),
        };
        let mut header = Header {
            name: from.as_mut_ptr().cast(),
            name_len: 12,
            vectors: &mut vector,
            vectors_len: 1,
            control: control.as_mut_ptr(),
            control_len: size_of_val(&control),
            flags: 0,
        };
        // SAFETY: the sockaddr_nl, the vector, the datagram, and the control
        // buffer are distinct live buffers of the lengths given. With
        // MSG_TRUNC the kernel still writes no more than the buffer's size.
        let n = unsafe { recvmsg(socket.as_raw_fd(), &mut header, MSG_TRUNC) };
        if n < 0 {
            let error = Error::last_os_error();
            match error.raw_os_error() {
                _ if error.kind() == ErrorKind::Interrupted => continue,
                Some(ENOBUFS) => return Err(ErrorKind::OutOfMemory.into()),
                _ => return Err(error),
            }
        }
        if header.name_len != 12 || from[0] != AF_NETLINK as u32 {
            return Err(ErrorKind::InvalidData.into());
        }
        // Another process may write to this socket's port: only port 0 is
        // the kernel.
        if from[1] != 0 {
            continue;
        }
        // The only control message that is ever asked for, whose data is an int.
        let control: Vec<u8> = control
            .iter()
            .flat_map(|w| w.to_ne_bytes())
            .take(header.control_len)
            .collect();
        let namespace = control_header(&control)
            .filter(|h| (h.1, h.2) == (SOL_NETLINK, NETLINK_LISTEN_ALL_NSID))
            .and_then(|_| control.get(16..20)?.try_into().ok())
            .map(u32::from_ne_bytes);
        let whole = datagram.get(..n as usize);
        return whole
            .map(|d| (d, namespace))
            .ok_or(ErrorKind::InvalidData.into());
    }
}

/// A socket that belongs to multicast groups, room for a datagram, and the
/// network namespace of the last one.
pub struct Listener(OwnedFd, Vec<u8>, Option<u32>);
impl Listener {
    pub fn join(protocol: i32, groups: &[u32]) -> Result<Self> {
        let socket = open(AF_NETLINK, SOCK_RAW, protocol)?;
        // struct sockaddr_nl. Port 0 asks for one of the kernel's choice: a
        // socket without one has the kernel's own, which hears nothing.
        let any = [AF_NETLINK as u32, 0, 0];
        // SAFETY: the 12-byte sockaddr_nl is readable for this call.
        if unsafe { bind(socket.as_raw_fd(), any.as_ptr().cast(), 12) } < 0 {
            return Err(Error::last_os_error());
        }
        for group in groups {
            // SAFETY: the option value is one readable int for this call.
            let rc = unsafe {
                setsockopt(
                    socket.as_raw_fd(),
                    SOL_NETLINK,
                    NETLINK_ADD_MEMBERSHIP,
                    (&raw const *group).cast(),
                    4,
                )
            };
            if rc < 0 {
                return Err(Error::last_os_error());
            }
        }
        Ok(Self(socket, vec![0; DATAGRAM], None))
    }
    pub fn everywhere(&self) -> Result<()> {
        let fd = self.0.as_raw_fd();
        let on = 1i32;
        // SAFETY: the option value is one readable int for this call.
        match unsafe {
            setsockopt(
                fd,
                SOL_NETLINK,
                NETLINK_LISTEN_ALL_NSID,
                (&raw const on).cast(),
                4,
            )
        } {
            0 => Ok(()),
            _ => Err(Error::last_os_error()),
        }
    }
    pub fn namespace(&self) -> Option<u32> {
        self.2
    }
    pub fn next(&mut self) -> Result<Vec<u8>> {
        let (datagram, namespace) = receive(&self.0, &mut self.1)?;
        self.2 = namespace;
        Ok(datagram.into())
    }
}
