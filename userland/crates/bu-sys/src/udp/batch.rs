//! Many datagrams at once, in one call where the system has one for that
//! (recvmmsg(2), sendmmsg(2), and the option UDP_SEGMENT of udp(7)), and the
//! address of this side that each came to, which its answer has to come from.
use super::set;
use crate::icmp6::{address, control_header, Header, Vector, ALIGN, CONTROL_HEADER};
use crate::tcp::Address;
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    os::fd::AsRawFd,
};

/// The most datagrams of one call.
const MOST: usize = 32;
type Control = [u64; 10];

/// IP_PKTINFO and IPV6_PKTINFO, or IP_RECVDSTADDR on FreeBSD: the level, the option
/// that asks for it, and the kind of the message.
const fn local_option(six: bool) -> (i32, i32, i32) {
    let is_mac = cfg!(target_os = "macos");
    match (super::LINUX, six) {
        (true, false) => (0, 8, 8),
        (true, true) => (41, 49, 50),
        (false, false) if is_mac => (0, 26, 26),
        (false, false) => (0, 7, 7),
        (false, true) => (41, if is_mac { 61 } else { 36 }, 46),
    }
}
/// Have each datagram tell which address of this side it came to.
pub fn tell_local(socket: &UdpSocket, six: bool) -> io::Result<()> {
    let (level, option, _) = local_option(six);
    set(socket, (level, option, 1))
}

/// Datagrams that arrived together.
pub struct Inbox {
    data: Vec<u8>,
    /// The room for each.
    size: usize,
    came: Vec<(usize, SocketAddr, Option<IpAddr>)>,
}
impl Inbox {
    /// One for datagrams of up to `size` bytes.
    pub fn new(size: usize) -> Self {
        Self {
            data: vec![0; size * MOST],
            size,
            came: Vec::new(),
        }
    }
    /// Take what waits, and return how many datagrams that is. WouldBlock says that there
    /// are none.
    pub fn receive(&mut self, socket: &UdpSocket) -> io::Result<usize> {
        self.came.clear();
        let mut names: [Address; MOST] = std::array::from_fn(|_| Address([0; 28]));
        let mut controls = [Control::default(); MOST];
        let mut vectors: [Vector; MOST] = std::array::from_fn(|at| Vector {
            base: self.data[at * self.size..].as_mut_ptr(),
            len: self.size,
        });
        let mut all: [Many; MOST] = std::array::from_fn(|at| Many {
            header: Header {
                name: names[at].0.as_mut_ptr(),
                name_len: 28,
                vectors: &mut vectors[at],
                vectors_len: 1,
                control: controls[at].as_mut_ptr(),
                control_len: size_of::<Control>() as _,
                flags: 0,
            },
            size: 0,
        });
        // SAFETY: each header has a name, a vector, and a control buffer of its own with the
        // lengths given, and the vectors name parts of `data` that do not touch.
        let count = again(|| unsafe { receive(socket.as_raw_fd(), &mut all) })?;
        for (at, one) in all[..count].iter().enumerate() {
            let length = (one.header.control_len as usize).min(size_of::<Control>());
            let bytes: [[u8; 8]; 10] = controls[at].map(u64::to_ne_bytes);
            let name = &names[at].0[..28.min(one.header.name_len as usize)];
            // One without a sender cannot get an answer.
            let peer = peer(name).unwrap_or((Ipv4Addr::UNSPECIFIED, 0).into());
            let local = local(&bytes.as_flattened()[..length]);
            self.came
                .push(((one.size as usize).min(self.size), peer, local));
        }
        Ok(count)
    }
    pub fn is_full(&self) -> bool {
        self.came.len() == MOST
    }
    /// One of them, who sent it, and the address that it came to.
    pub fn get(&mut self, at: usize) -> (&mut [u8], SocketAddr, Option<IpAddr>) {
        let (size, peer, local) = self.came[at];
        let start = at * self.size;
        (&mut self.data[start..start + size], peer, local)
    }
}
/// The mmsghdr of recvmmsg(2).
#[repr(C)]
struct Many {
    header: Header,
    size: u32,
}
fn again<T>(mut call: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match call() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
            result => return result,
        }
    }
}
/// MSG_DONTWAIT.
const NOW: i32 = if super::LINUX { 0x40 } else { 0x80 };

/// # Safety
///
/// Each header has to name live buffers that nothing else uses.
#[cfg(target_os = "linux")]
unsafe fn receive(fd: i32, all: &mut [Many]) -> io::Result<usize> {
    let args = [
        fd as usize,
        all.as_mut_ptr() as usize,
        all.len(),
        NOW as usize,
        0,
        0,
    ];
    // SAFETY: the array has as many headers as the call hears, and the caller vouches for them.
    unsafe { crate::calls::call(crate::calls::number::RECVMMSG, args) }
}
/// # Safety
///
/// Each header has to name live buffers that nothing else uses.
#[cfg(not(target_os = "linux"))]
unsafe fn receive(fd: i32, all: &mut [Many]) -> io::Result<usize> {
    for (at, one) in all.iter_mut().enumerate() {
        // SAFETY: the caller vouches for the header.
        let size = unsafe { crate::icmp6::recvmsg(fd, &mut one.header, NOW) };
        if size < 0 {
            // What came before counts, and an error shows again.
            return if at > 0 {
                Ok(at)
            } else {
                Err(io::Error::last_os_error())
            };
        }
        one.size = size as u32;
    }
    Ok(all.len())
}

/// Read a sockaddr_in or a sockaddr_in6.
fn peer(bytes: &[u8]) -> Option<SocketAddr> {
    if let Some(six) = address(bytes) {
        return Some(six.into());
    }
    let bytes: &[u8; 8] = bytes.first_chunk()?;
    let [_, _, high, low, a, b, c, d] = *bytes;
    Some((Ipv4Addr::new(a, b, c, d), u16::from_be_bytes([high, low])).into())
}
/// Find the address that a datagram came to.
fn local(mut control: &[u8]) -> Option<IpAddr> {
    while let Some((length, level, kind)) = control_header(control) {
        let data = control.get(CONTROL_HEADER..length)?;
        let is = |six| (level, kind) == (local_option(six).0, local_option(six).2);
        if is(true) {
            return Some(IpAddr::from(*data.first_chunk::<16>()?));
        } else if is(false) {
            // The last member of an in_pktinfo, or an in_addr alone.
            return Some(IpAddr::from(*data.last_chunk::<4>()?));
        }
        control = control.get(length.next_multiple_of(ALIGN)..)?;
    }
    None
}

/// The control messages of datagrams from this address, and of datagrams that a larger one is cut
/// into.
fn control(peer: SocketAddr, local: Option<IpAddr>, cut: Option<u16>) -> (Control, usize) {
    let mut out = Vec::new();
    let mut add = |level: i32, kind: i32, data: &[u8]| {
        let start = out.len();
        let length = CONTROL_HEADER + data.len();
        // A length of 4 or 8 bytes, whose low ones come first on each processor here.
        out.extend(&(length as u64).to_le_bytes()[..CONTROL_LENGTH]);
        out.extend([level, kind].map(i32::to_ne_bytes).as_flattened());
        out.resize(start + CONTROL_HEADER, 0);
        out.extend(data);
        out.resize(start + length.next_multiple_of(ALIGN), 0);
    };
    let (level, _, kind) = local_option(peer.is_ipv6());
    match local {
        Some(IpAddr::V6(ip)) if peer.is_ipv6() => {
            // An address that counts on one link needs the number of that.
            let link = match peer {
                SocketAddr::V6(peer) if ip.is_unicast_link_local() => peer.scope_id(),
                _ => 0,
            };
            add(
                level,
                kind,
                &[&ip.octets()[..], &link.to_ne_bytes()].concat(),
            );
        }
        Some(IpAddr::V4(ip)) if peer.is_ipv4() && cfg!(target_os = "freebsd") => {
            add(level, kind, &ip.octets());
        }
        Some(IpAddr::V4(ip)) if peer.is_ipv4() => {
            add(level, kind, &[[0; 4], ip.octets(), [0; 4]].concat());
        }
        _ => (),
    }
    if let Some(size) = cut {
        // SOL_UDP and UDP_SEGMENT.
        add(17, 103, &size.to_ne_bytes());
    }
    let mut control = Control::default();
    for (word, bytes) in control.iter_mut().zip(out.chunks(8)) {
        let mut whole = [0; 8];
        whole[..bytes.len()].copy_from_slice(bytes);
        *word = u64::from_ne_bytes(whole);
    }
    (control, out.len())
}
const CONTROL_LENGTH: usize = if super::LINUX { 8 } else { 4 };

/// Send datagrams to one address, from one of this side if that is known. With `cuts`, the
/// system gets those of one size as a single large one, where it can cut that itself.
///
/// The answer is how many are gone, which can be less than all if the system has no room
/// for now. One that the network refuses is gone too, as any can get lost.
pub fn send(
    socket: &UdpSocket,
    (peer, local): (SocketAddr, Option<IpAddr>),
    datagrams: &[Vec<u8>],
    cuts: bool,
) -> io::Result<usize> {
    let mut gone = 0;
    let mut cuts = cuts && cfg!(target_os = "linux");
    while gone < datagrams.len() {
        let groups = group(&datagrams[gone..], cuts);
        match again(|| send_groups(socket, peer, local, &groups)) {
            Ok(count) => gone += groups[..count].iter().map(|own| own.len()).sum::<usize>(),
            // ENOBUFS is the same on a full interface.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock || is_full(&error) => break,
            // Some interfaces cannot cut.
            Err(_) if groups[0].len() > 1 => cuts = false,
            Err(_) => gone += 1,
        }
    }
    Ok(gone)
}
fn is_full(error: &io::Error) -> bool {
    error.raw_os_error() == Some(if super::LINUX { 105 } else { 55 })
}
/// The parts of a list of datagrams of which each goes out as one.
fn group(datagrams: &[Vec<u8>], cuts: bool) -> Vec<&[Vec<u8>]> {
    /// The most that a system cuts, and the most that a datagram holds.
    const LIMITS: (usize, usize) = (64, 65_000);
    if !cuts {
        return datagrams.chunks(1).take(MOST).collect();
    }
    let mut groups = Vec::new();
    let mut rest = datagrams;
    while let Some(first) = rest.first().filter(|_| groups.len() < MOST) {
        let most = LIMITS.0.min(LIMITS.1 / first.len().max(1)).max(1);
        let same = rest
            .iter()
            .take(most)
            .take_while(|own| own.len() == first.len())
            .count();
        // The last one can be smaller.
        let is_last = rest
            .get(same)
            .is_some_and(|own| same < most && own.len() < first.len());
        let (own, others) = rest.split_at(same + usize::from(is_last));
        groups.push(own);
        rest = others;
    }
    groups
}
fn send_groups(
    socket: &UdpSocket,
    peer: SocketAddr,
    local: Option<IpAddr>,
    groups: &[&[Vec<u8>]],
) -> io::Result<usize> {
    let mut name = Address::of(peer);
    let name_len = if peer.is_ipv4() { 16 } else { 28 };
    let cut = |group: &&[Vec<u8>]| (group.len() > 1).then(|| group[0].len() as u16);
    let mut controls: Vec<_> = groups
        .iter()
        .map(|own| control(peer, local, cut(own)))
        .collect();
    let mut vectors: Vec<Vector> = groups
        .iter()
        .flat_map(|own| own.iter())
        .map(|own| Vector {
            base: own.as_ptr().cast_mut(),
            len: own.len(),
        })
        .collect();
    let mut rest = &mut vectors[..];
    let mut all = Vec::with_capacity(groups.len());
    for (group, (control, control_len)) in groups.iter().zip(&mut controls) {
        let (own, others) = std::mem::take(&mut rest).split_at_mut(group.len());
        rest = others;
        all.push(Many {
            header: Header {
                name: name.0.as_mut_ptr(),
                name_len,
                vectors: own.as_mut_ptr(),
                vectors_len: own.len() as _,
                control: if *control_len == 0 {
                    std::ptr::null_mut()
                } else {
                    control.as_mut_ptr()
                },
                control_len: *control_len as _,
                flags: 0,
            },
            size: 0,
        });
    }
    // SAFETY: each header names the address, the vectors of its own datagrams, and its own
    // control buffer. All of them live until the call is over, and it only reads them.
    unsafe { give(socket.as_raw_fd(), &mut all) }
}
/// # Safety
///
/// Each header has to name live buffers.
#[cfg(target_os = "linux")]
unsafe fn give(fd: i32, all: &mut [Many]) -> io::Result<usize> {
    let args = [
        fd as usize,
        all.as_mut_ptr() as usize,
        all.len(),
        NOW as usize,
        0,
        0,
    ];
    // SAFETY: the array has as many headers as the call hears, and the caller vouches for them.
    unsafe { crate::calls::call(crate::calls::number::SENDMMSG, args) }
}
/// # Safety
///
/// Each header has to name live buffers.
#[cfg(not(target_os = "linux"))]
unsafe fn give(fd: i32, all: &mut [Many]) -> io::Result<usize> {
    // SAFETY: the signature follows send(2).
    unsafe extern "C" {
        fn sendmsg(fd: i32, message: *const Header, flags: i32) -> isize;
    }
    for (at, one) in all.iter().enumerate() {
        // SAFETY: the caller vouches for the header.
        if unsafe { sendmsg(fd, &one.header, NOW) } < 0 {
            return if at > 0 {
                Ok(at)
            } else {
                Err(io::Error::last_os_error())
            };
        }
    }
    Ok(all.len())
}

#[test]
fn datagrams_go_and_come_together() {
    for any in ["0.0.0.0:0", "[::]:0"] {
        // A system without IPv6 has nothing to test there.
        let Ok(server) = UdpSocket::bind(any) else {
            continue;
        };
        let six = any.starts_with('[');
        tell_local(&server, six).unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        let home: IpAddr = if six { "::1" } else { "127.0.0.1" }.parse().unwrap();
        let client = UdpSocket::bind((home, 0)).unwrap();
        let own = client.local_addr().unwrap();
        client.set_nonblocking(true).unwrap();
        let mut inbox = Inbox::new(1500);
        assert_eq!(
            inbox.receive(&server).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        for cuts in [false, true] {
            let sizes = [1200, 1200, 1200, 700, 1200, 1400, 1];
            let all: Vec<Vec<u8>> = (1..).zip(sizes).map(|(at, size)| vec![at; size]).collect();
            let mut check = |to: &UdpSocket, from: SocketAddr, at: Option<IpAddr>| {
                let mut got = Vec::new();
                while got.len() < all.len() {
                    let count = match inbox.receive(to) {
                        Ok(count) => count,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => 0,
                        Err(error) => panic!("{error}"),
                    };
                    for at_place in 0..count {
                        let (data, peer, local) = inbox.get(at_place);
                        assert_eq!((peer, local), (from, at));
                        got.push(data.to_vec());
                    }
                }
                assert_eq!(got, all);
            };
            assert_eq!(
                send(&client, ((home, port).into(), None), &all, cuts).unwrap(),
                7
            );
            check(&server, own, Some(home));
            assert_eq!(send(&server, (own, Some(home)), &all, cuts).unwrap(), 7);
            check(&client, (home, port).into(), None);
        }
    }
}
