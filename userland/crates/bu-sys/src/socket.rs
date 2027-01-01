//! Sockets that need an option, a local address, or a queue length before
//! they connect or listen, for socat and nc. The standard library sets these
//! only on a socket that is already in use. It takes over from here: its
//! streams and listeners are made from the descriptor.
use crate::numbers;
use crate::tcp::{Address, IPV6};
use std::{
    ffi::c_void,
    io,
    net::{SocketAddr, TcpStream},
    os::{
        fd::{AsRawFd, BorrowedFd, OwnedFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::Path,
    time::Duration,
};

// SAFETY: the signatures follow bind(2), connect(2), and setsockopt(2), with an address passed
// as bytes.
unsafe extern "C" {
    fn bind(fd: i32, addr: *const u8, len: u32) -> i32;
    fn connect(fd: i32, addr: *const u8, len: u32) -> i32;
    fn setsockopt(fd: i32, level: i32, option: i32, value: *const c_void, len: u32) -> i32;
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Stream = 1,
    Datagram = 2,
}

/// Socket options that differ in number between systems.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setting {
    ReuseAddress,
    ReusePort,
    KeepAlive,
    Broadcast,
    SendBuffer,
    ReceiveBuffer,
    TypeOfService,
    TimeToLive,
    TrafficClass,
    HopLimit,
    OnlySix,
    SegmentSize,
    NoDelay,
    KeepIdle,
    KeepInterval,
    KeepCount,
    Debug,
    /// Send only to a host on a network of this machine.
    SkipRouting,
    /// The least time to live of a packet that the socket takes.
    LeastTimeToLive,
    LeastHopLimit,
    /// Hold back the first packet of a connection until there are data for it.
    FastOpen,
    /// The priority of packets in the system, from which a VLAN takes its own.
    Priority,
    /// Acknowledge what arrived at once, and not with the next data. The system goes back to
    /// its own ways later (tcp(7)).
    QuickAck,
    /// Come from any address, also from one that this machine does not have: IP_TRANSPARENT and
    /// IPV6_TRANSPARENT of ip(7), or IP_BINDANY and IPV6_BINDANY of ip(4) and ip6(4) on FreeBSD.
    /// It needs rights.
    AnyAddress,
    AnySixAddress,
}
impl Setting {
    /// The level and the option.
    fn numbers(self) -> Option<(i32, i32)> {
        let linux = cfg!(any(target_os = "linux", target_os = "breenix"));
        let general = |here: i32, there: i32| Some(if linux { (1, here) } else { (0xffff, there) });
        let pick =
            |level: i32, here: i32, there: i32| Some((level, if linux { here } else { there }));
        match self {
            Self::ReuseAddress => general(2, 4),
            Self::ReusePort => general(15, 0x200),
            Self::KeepAlive => general(9, 8),
            Self::Broadcast => general(6, 0x20),
            Self::SendBuffer => general(7, 0x1001),
            Self::ReceiveBuffer => general(8, 0x1002),
            Self::TypeOfService => pick(0, 1, 3),
            Self::TimeToLive => pick(0, 2, 4),
            Self::TrafficClass => pick(41, 67, if cfg!(target_os = "macos") { 36 } else { 61 }),
            Self::HopLimit => pick(41, 16, 4),
            Self::OnlySix => pick(41, 26, 27),
            Self::NoDelay => Some((6, 1)),
            Self::SegmentSize => Some((6, 2)),
            Self::KeepIdle if linux => Some((6, 4)),
            Self::KeepInterval if linux => Some((6, 5)),
            Self::KeepCount if linux => Some((6, 6)),
            Self::KeepIdle if cfg!(target_os = "macos") => Some((6, 0x10)),
            Self::KeepInterval if cfg!(target_os = "macos") => Some((6, 0x101)),
            Self::KeepCount if cfg!(target_os = "macos") => Some((6, 0x102)),
            Self::Debug => general(1, 1),
            Self::SkipRouting => general(5, 0x10),
            Self::LeastTimeToLive if linux => Some((0, 21)),
            Self::LeastTimeToLive if cfg!(target_os = "freebsd") => Some((0, 66)),
            Self::LeastHopLimit if linux => Some((41, 73)),
            Self::FastOpen if linux => Some((6, 30)),
            Self::Priority if linux => Some((1, 12)),
            Self::QuickAck if cfg!(target_os = "linux") => Some((6, 12)),
            Self::AnyAddress if linux => Some((0, 19)),
            Self::AnySixAddress if linux => Some((41, 75)),
            Self::AnyAddress if cfg!(target_os = "freebsd") => Some((0, 24)),
            Self::AnySixAddress if cfg!(target_os = "freebsd") => Some((41, 64)),
            _ => None,
        }
    }
}

/// A new socket for the family of ADDRESS. A program run later does not get
/// it.
pub fn create(address: SocketAddr, kind: Kind) -> io::Result<OwnedFd> {
    create_for(address, kind as i32, 0)
}
/// A new stream socket that can use several paths at once (RFC 8684), where the
/// system has them.
pub fn create_multipath(address: SocketAddr) -> io::Result<OwnedFd> {
    if !cfg!(any(target_os = "linux", target_os = "breenix")) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    create_for(address, Kind::Stream as i32, 262)
}
/// A new socket for the family of ADDRESS, with the other numbers of socket(2).
pub fn create_for(address: SocketAddr, kind: i32, protocol: i32) -> io::Result<OwnedFd> {
    let family = if address.is_ipv4() {
        2
    } else {
        i32::from(IPV6)
    };
    let fd = numbers::open_socket(family, kind, protocol)?;
    crate::launch::inherit(fd.as_raw_fd(), true)?;
    Ok(fd)
}

/// A new stream socket for a path, which does not wait. Std makes and connects one in one step,
/// and waits then while the other end has no room for it.
pub fn create_local() -> io::Result<OwnedFd> {
    let fd = numbers::open_socket(LOCAL, Kind::Stream as i32, 0)?;
    crate::launch::inherit(fd.as_raw_fd(), true)?;
    let socket = UnixStream::from(fd);
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}
/// AF_UNIX, and the room for a path in its address (unix(7)).
const LOCAL: i32 = 1;
pub const PATH: usize = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    108
} else {
    104
};
/// The address of a path, with its length: two bytes for the family, and the path with a zero at
/// its end.
fn local(path: &Path) -> io::Result<([u8; 2 + PATH], u32)> {
    let path = path.as_os_str().as_bytes();
    if path.is_empty() || path.contains(&0) || path.len() >= PATH {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = [0; 2 + PATH];
    let size = 2 + path.len() + 1;
    let head = if cfg!(any(target_os = "linux", target_os = "breenix")) {
        (LOCAL as u16).to_ne_bytes()
    } else {
        [size as u8, LOCAL as u8]
    };
    bytes[..2].copy_from_slice(&head);
    bytes[2..size - 1].copy_from_slice(path);
    Ok((bytes, size as u32))
}
/// Give a socket of `create_local` its path.
pub fn bind_local(fd: BorrowedFd<'_>, path: &Path) -> io::Result<()> {
    let (bytes, size) = local(path)?;
    // SAFETY: the address is initialized and live for the call, which reads `size` bytes of it.
    checked(unsafe { bind(fd.as_raw_fd(), bytes.as_ptr(), size) })
}
/// Connect it to a path. It fails when that takes a wait.
pub fn connect_local(fd: BorrowedFd<'_>, path: &Path) -> io::Result<()> {
    let (bytes, size) = local(path)?;
    // SAFETY: the address is initialized and live for the call, which reads `size` bytes of it.
    checked(unsafe { connect(fd.as_raw_fd(), bytes.as_ptr(), size) })
}

/// The user of the process that made the other end of a local socket (unix(7), and getpeereid(3)
/// of macOS and FreeBSD).
pub fn peer_user(fd: BorrowedFd<'_>) -> io::Result<u32> {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    {
        // SAFETY: the signature follows getsockopt(2).
        unsafe extern "C" {
            fn getsockopt(
                fd: i32,
                level: i32,
                option: i32,
                value: *mut c_void,
                len: *mut u32,
            ) -> i32;
        }
        const SOL_SOCKET: i32 = 1;
        const SO_PEERCRED: i32 = 17;
        // struct ucred: the process, the user, and the group.
        let mut who = [0u32; 3];
        let mut len = size_of_val(&who) as u32;
        let at = who.as_mut_ptr().cast();
        // SAFETY: the kernel writes up to `len` bytes to the live array, which has as many, and
        // the length to the live integer. Any bytes are integers.
        checked(unsafe { getsockopt(fd.as_raw_fd(), SOL_SOCKET, SO_PEERCRED, at, &mut len) })?;
        match len as usize == size_of_val(&who) {
            true => Ok(who[1]),
            false => Err(io::ErrorKind::InvalidData.into()),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    {
        // SAFETY: the signature follows getpeereid(3).
        unsafe extern "C" {
            fn getpeereid(fd: i32, user: *mut u32, group: *mut u32) -> i32;
        }
        let (mut user, mut group) = (0, 0);
        // SAFETY: the call writes one integer to each of the two live ones.
        checked(unsafe { getpeereid(fd.as_raw_fd(), &mut user, &mut group) })?;
        Ok(user)
    }
}

/// Set an option that takes an integer.
pub fn set(fd: BorrowedFd<'_>, setting: Setting, value: i32) -> io::Result<()> {
    let (level, option) = setting.numbers().ok_or(io::ErrorKind::Unsupported)?;
    set_bytes(fd, level, option, &value.to_ne_bytes())
}

/// Let the socket come from any address of this family.
pub fn take_any_address(fd: BorrowedFd<'_>, address: SocketAddr) -> io::Result<()> {
    let setting = match address {
        SocketAddr::V4(_) => Setting::AnyAddress,
        SocketAddr::V6(_) => Setting::AnySixAddress,
    };
    set(fd, setting, 1)
}

/// Have the close of a connection reset it, and not wait for anything: SO_LINGER, on for no
/// seconds (socket(7), and setsockopt(2) of FreeBSD and macOS).
pub fn reset_on_close(fd: BorrowedFd<'_>) -> io::Result<()> {
    let linux = cfg!(any(target_os = "linux", target_os = "breenix"));
    let (level, option) = if linux { (1, 13) } else { (0xffff, 0x80) };
    let linger = [1i32, 0].map(i32::to_ne_bytes);
    set_bytes(fd, level, option, linger.as_flattened())
}

/// The options whose value can be longer than four bytes and holds no address in memory:
/// IP_OPTIONS, IP_MULTICAST_IF, SO_LINGER, and SO_BINDTODEVICE of ip(7) and socket(7), and
/// IPV6_RTHDR of RFC 3542, whose value is the routing header itself, and PACKET_ADD_MEMBERSHIP of
/// packet(7), and the first three and the routing header of ip(4), setsockopt(2), and ip6(4) on
/// FreeBSD and macOS.
const PLAIN: &[(i32, i32)] = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    &[(0, 4), (0, 32), (1, 13), (1, 25), (41, 57), (263, 1)]
} else {
    &[(0, 1), (0, 9), (0xffff, 0x80), (41, 51)]
};
/// The length of an integer. An address is longer on every system that this crate knows.
const SHORT: usize = 4;

/// Set an option by its numbers, which the caller takes from the system's own headers. The value
/// has at most four bytes, unless the option is in `PLAIN`: the kernel follows an address in the
/// value of some others, such as SO_ATTACH_FILTER of Linux, wherever it leads.
pub fn set_bytes(fd: BorrowedFd<'_>, level: i32, option: i32, value: &[u8]) -> io::Result<()> {
    let is_known = value.len() <= SHORT || PLAIN.contains(&(level, option));
    let len = u32::try_from(value.len()).ok().filter(|_| is_known);
    let len = len.ok_or(io::ErrorKind::InvalidInput)?;
    // SAFETY: the kernel reads the live value, within the length given, and by the check above
    // the value holds no address.
    checked(unsafe { setsockopt(fd.as_raw_fd(), level, option, value.as_ptr().cast(), len) })
}

/// The longest key of a TCP MD5 signature.
pub const SIGNATURE_KEY: usize = 80;

/// Sign each segment to PEER with KEY, and take only those of it that are signed so (RFC 2385), for a socket of TCP:
/// TCP_MD5SIG with the `struct tcp_md5sig` of Linux's published linux/tcp.h. With PREFIX, that many bits of the
/// address name the peers, by TCP_MD5SIG_EXT. An empty key takes the one of the peer away.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn set_signature(
    fd: BorrowedFd<'_>, peer: std::net::IpAddr, prefix: Option<u8>, key: &[u8],
) -> io::Result<()> {
    const FLAG_PREFIX: u8 = 1;
    if key.len() > SIGNATURE_KEY {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // The address has 128 bytes. The flags, the length of the prefix, that of the key in two bytes, and the number
    // of an interface are after it, and then the key.
    let mut value = crate::accounts::session::Secret(vec![0; 136 + SIGNATURE_KEY]);
    let bytes = &mut value.0;
    match peer {
        std::net::IpAddr::V4(ip) => {
            bytes[..2].copy_from_slice(&2u16.to_ne_bytes());
            bytes[4..8].copy_from_slice(&ip.octets());
        }
        std::net::IpAddr::V6(ip) => {
            bytes[..2].copy_from_slice(&10u16.to_ne_bytes());
            bytes[8..24].copy_from_slice(&ip.octets());
        }
    }
    if let Some(prefix) = prefix {
        bytes[128..130].copy_from_slice(&[FLAG_PREFIX, prefix]);
    }
    bytes[130..132].copy_from_slice(&(key.len() as u16).to_ne_bytes());
    bytes[136..][..key.len()].copy_from_slice(key);
    let option = if prefix.is_some() { 32 } else { 14 };
    // SAFETY: the kernel reads the live value, within its length. It is the record above, which holds an address of
    // the network and none in memory.
    checked(unsafe {
        setsockopt(fd.as_raw_fd(), 6, option, bytes.as_ptr().cast(), bytes.len() as u32)
    })
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn set_signature(_: BorrowedFd<'_>, _: std::net::IpAddr, _: Option<u8>, _: &[u8]) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Send and receive only through the interface NAME: SO_BINDTODEVICE.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn set_interface(fd: BorrowedFd<'_>, name: &[u8]) -> io::Result<()> {
    set_bytes(fd, 1, 25, name)
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn set_interface(_: BorrowedFd<'_>, _: &[u8]) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn length(address: SocketAddr) -> u32 {
    if address.is_ipv4() {
        16
    } else {
        28
    }
}

pub fn set_local(fd: BorrowedFd<'_>, address: SocketAddr) -> io::Result<()> {
    let bytes = Address::of(address);
    // SAFETY: the address is aligned, initialized, and live for the call, and
    // its length is the one of its family.
    checked(unsafe { bind(fd.as_raw_fd(), bytes.0.as_ptr(), length(address)) })
}

/// Wait for connections, with at most BACKLOG of them not yet accepted.
pub fn set_listening(fd: BorrowedFd<'_>, backlog: i32) -> io::Result<()> {
    checked(numbers::listen(fd.as_raw_fd(), backlog))
}

/// Connect, waiting no longer than TIMEOUT for a stream.
pub fn set_remote(
    fd: BorrowedFd<'_>,
    address: SocketAddr,
    timeout: Option<Duration>,
) -> io::Result<()> {
    let bytes = Address::of(address);
    // Std's blocking mode and pending error work on any socket.
    let stream = TcpStream::from(fd.try_clone_to_owned()?);
    stream.set_nonblocking(timeout.is_some())?;
    // SAFETY: the address is aligned, initialized, and live for the call, and
    // its length is the one of its family.
    let result = checked(unsafe { connect(fd.as_raw_fd(), bytes.0.as_ptr(), length(address)) });
    if let (Err(error), Some(limit)) = (&result, timeout) {
        if error.raw_os_error() == Some(PENDING) {
            crate::tcp::wait(&stream, limit)?;
            if let Some(error) = stream.take_error()? {
                return Err(error);
            }
            return stream.set_nonblocking(false);
        }
    }
    result?;
    stream.set_nonblocking(false)
}

/// Begin to connect a stream that does not wait. Whether it is connected already; if not, it can
/// be written once it is, or once it has an error.
pub fn begin_remote(fd: BorrowedFd<'_>, address: SocketAddr) -> io::Result<bool> {
    let bytes = Address::of(address);
    // SAFETY: the address is aligned, initialized, and live for the call, and
    // its length is the one of its family.
    let result = checked(unsafe { connect(fd.as_raw_fd(), bytes.0.as_ptr(), length(address)) });
    match result {
        Err(error) if error.raw_os_error() == Some(PENDING) => Ok(false),
        result => result.map(|()| true),
    }
}
/// The error of a connection that is not there yet, EINPROGRESS.
const PENDING: i32 = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    115
} else {
    36
};

fn checked(result: i32) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether the next read of a stream with urgent data gets what came ahead of them. Such a
/// read stops where the urgent data begin.
pub fn ahead_of_urgent(fd: BorrowedFd<'_>) -> io::Result<bool> {
    // SAFETY: the signatures follow select(2) and ioctl(2).
    unsafe extern "C" {
        fn select(
            count: i32,
            read: *mut [u32; 32],
            write: *mut [u32; 32],
            except: *mut [u32; 32],
            time: *mut [i64; 2],
        ) -> i32;
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        fn ioctl(fd: i32, request: usize, ...) -> i32;
        #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
        fn ioctl(fd: i32, request: u64, ...) -> i32;
    }
    // poll(2) of macOS says nothing about urgent data. An fd_set has 1024 bits, and on a
    // machine that puts the low byte first, its words can have any size.
    let number = fd.as_raw_fd();
    let (mut set, bit) = ([0u32; 32], 1 << (number % 32));
    let Some(word) = usize::try_from(number / 32)
        .ok()
        .and_then(|at| set.get_mut(at))
    else {
        return Ok(false);
    };
    *word = bit;
    // SAFETY: the set has the size of an fd_set, and the number is below its number of bits.
    // The time is ours to write too: Linux puts what is left of it there. Std has no select.
    let count = unsafe {
        select(
            number + 1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut set,
            &mut [0; 2],
        )
    };
    checked(count)?;
    if count == 0 {
        return Ok(false);
    }
    // SIOCATMARK of sockatmark(3), which FreeBSD and macOS number alike.
    let request = if cfg!(any(target_os = "linux", target_os = "breenix")) {
        0x8905
    } else {
        0x4004_7307
    };
    let mut there = 0i32;
    // SAFETY: the request writes one int, which outlives the call.
    checked(unsafe { ioctl(fd.as_raw_fd(), request, &mut there as *mut i32) })?;
    Ok(there == 0)
}

// SAFETY: the signature follows send(2).
unsafe extern "C" {
    fn send(fd: i32, buf: *const u8, len: usize, flags: i32) -> isize;
}

/// Send BYTES on a stream, the last of them as urgent data, which the other end
/// can see before it reads what came earlier.
pub fn send_urgent(fd: BorrowedFd<'_>, bytes: &[u8]) -> io::Result<()> {
    const MSG_OOB: i32 = 1;
    // SAFETY: the kernel reads the live bytes, within the length given.
    let sent = unsafe { send(fd.as_raw_fd(), bytes.as_ptr(), bytes.len(), MSG_OOB) };
    match usize::try_from(sent) {
        Err(_) => Err(io::Error::last_os_error()),
        Ok(count) if count < bytes.len() => Err(io::ErrorKind::WriteZero.into()),
        Ok(_) => Ok(()),
    }
}
