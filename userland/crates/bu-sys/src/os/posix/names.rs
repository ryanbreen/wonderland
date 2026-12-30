//! Native system and resolver records stay behind the byte-oriented API.
use super::{abi, checked};
use crate::NetworkInterface;
use std::{
    ffi::{c_char, c_void, CStr, OsString},
    io,
    net::IpAddr,
    os::unix::ffi::OsStringExt,
    ptr,
};

#[cfg(not(target_os = "linux"))]
use std::{
    ffi::CString,
    net::{SocketAddr, SocketAddrV6},
};

// getaddrinfo(3), LP64. See the host table for the two pointer offsets.
// resolver checks both pointers, the address length, and list traversal.
#[repr(C)]
#[derive(Default)]
struct Address {
    flags: i32,
    family: i32,
    kind: i32,
    protocol: i32,
    len: u32,
    #[cfg(not(target_os = "linux"))]
    canonical: *const c_char,
    socket: *const c_void,
    #[cfg(target_os = "linux")]
    canonical: *const c_char,
    next: *const Address,
}

// getifaddrs(3) on each host lists these fields first, in this order. The
// tests check them against the host's own listing.
#[repr(C)]
struct Interface {
    next: *const Interface,
    name: *const c_char,
    flags: u32,
    address: *const c_void,
    mask: *const c_void,
    #[cfg(target_os = "freebsd")]
    peer: *const c_void,
    #[cfg(target_os = "freebsd")]
    data: *const c_void,
}

/// The length of a buffer for getnameinfo(3).
#[cfg(target_os = "freebsd")]
type Capacity = usize;
#[cfg(not(target_os = "freebsd"))]
type Capacity = u32;

type Fields = [[u8; abi::UTS_WIDTH]; abi::UTS_COUNT];

extern "C" {
    fn uname(fields: *mut Fields) -> i32;
    // gethostname(3) on macOS and FreeBSD, sethostname(2) on Linux.
    #[cfg(target_os = "linux")]
    fn sethostname(name: *const u8, len: usize) -> i32;
    #[cfg(not(target_os = "linux"))]
    fn sethostname(name: *const u8, len: i32) -> i32;
    fn getaddrinfo(
        name: *const c_char,
        service: *const c_char,
        hints: *const Address,
        head: *mut *mut Address,
    ) -> i32;
    fn freeaddrinfo(head: *mut Address);
    #[cfg(not(target_os = "linux"))]
    fn gai_strerror(code: i32) -> *const c_char;
    fn getifaddrs(head: *mut *mut Interface) -> i32;
    fn freeifaddrs(head: *mut Interface);
    fn getnameinfo(
        addr: *const c_void,
        len: u32,
        host: *mut u8,
        size: Capacity,
        service: *mut c_char,
        capacity: Capacity,
        flags: i32,
    ) -> i32;
}

pub fn system_fields() -> io::Result<[OsString; 6]> {
    let mut fields = [[0; abi::UTS_WIDTH]; abi::UTS_COUNT];
    // SAFETY: uname(2) writes one utsname to the exclusive array, whose size system_names
    // checks.
    checked(unsafe { uname(&mut fields) })?;
    let mut result: [OsString; 6] = Default::default();
    for (dest, field) in result.iter_mut().zip(fields) {
        let value = CStr::from_bytes_until_nul(&field).map_err(|_| io::ErrorKind::InvalidData)?;
        *dest = OsString::from_vec(value.to_bytes().to_vec());
    }
    #[cfg(target_os = "freebsd")]
    for (index, name) in [(1, c"kern.hostname"), (3, c"kern.version")] {
        // The exported uname(3) truncates these to 31 bytes. sysctl(3)
        // returns the full strings checked by system_names against uname(1).
        if result[index].len() == abi::UTS_WIDTH - 1 {
            extern "C" {
                fn sysctlbyname(
                    name: *const c_char,
                    out: *mut u8,
                    len: *mut usize,
                    new: *const u8,
                    size: usize,
                ) -> i32;
            }
            let mut bytes = vec![0; 4096];
            let mut len = bytes.len();
            // SAFETY: sysctlbyname(3) reads the terminated name and writes at
            // most len bytes, the length of the private buffer, and then len. A
            // null new value makes the call a read. Std has no sysctl.
            checked(unsafe {
                sysctlbyname(name.as_ptr(), bytes.as_mut_ptr(), &mut len, ptr::null(), 0)
            })?;
            bytes.truncate(len);
            if bytes.pop() != Some(0) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if index == 3 && bytes.last() == Some(&b'\n') {
                bytes.pop();
            }
            result[index] = OsString::from_vec(bytes);
        }
    }
    Ok(result)
}

pub fn set_hostname(name: &[u8]) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let len = name.len();
    #[cfg(not(target_os = "linux"))]
    let len = name
        .len()
        .try_into()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: sethostname(2) only reads len bytes, the length of the live slice.
    checked(unsafe { sethostname(name.as_ptr(), len) })
}

/// A list from a successful getaddrinfo(3), so not null.
struct Answers(*mut Address);
impl Answers {
    fn iter(&self) -> impl Iterator<Item = &Address> {
        let mut next = self.0.cast_const();
        std::iter::from_fn(move || {
            // SAFETY: each pointer is null or a node of the list, which self keeps live and
            // unmodified.
            let entry = unsafe { next.as_ref() }?;
            next = entry.next;
            Some(entry)
        })
    }
}
impl Drop for Answers {
    fn drop(&mut self) {
        // SAFETY: self owns the list, and iter's borrows have ended.
        unsafe { freeaddrinfo(self.0) }
    }
}

fn answers(query: &CStr) -> io::Result<Answers> {
    let hints = Address {
        flags: abi::AI_CANONNAME,
        ..Address::default()
    };
    lookup(query, &hints).map_err(|_| io::ErrorKind::NotFound.into())
}
/// The error is the resolver's own number for it.
fn lookup(query: &CStr, hints: &Address) -> Result<Answers, i32> {
    let mut head = ptr::null_mut();
    // SAFETY: getaddrinfo(3) reads the terminated name and the hints, accepts a null
    // service, and writes one pointer to head.
    let rc = unsafe { getaddrinfo(query.as_ptr(), ptr::null(), hints, &mut head) };
    if rc != 0 || head.is_null() {
        return Err(rc);
    }
    Ok(Answers(head))
}

/// # Safety
/// `socket` must point to a socket address of `len` bytes.
unsafe fn numeric(socket: *const c_void, len: u32) -> io::Result<IpAddr> {
    // SAFETY: the caller vouches for the address.
    let text = unsafe { written(socket, len) }?;
    let ip = text.split('%').next().and_then(|ip| ip.parse().ok());
    ip.ok_or_else(|| io::ErrorKind::InvalidData.into())
}
/// An address as text, with the interface of a link-local one after a `%`.
///
/// # Safety
/// `socket` must point to a socket address of `len` bytes.
unsafe fn written(socket: *const c_void, len: u32) -> io::Result<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the caller vouches for the address. getnameinfo(3) writes at most
    // buf.len() bytes to the private buffer, and a null service of no capacity is skipped.
    let rc = unsafe {
        getnameinfo(
            socket,
            len,
            buf.as_mut_ptr(),
            buf.len() as Capacity,
            ptr::null_mut(),
            0,
            abi::NI_NUMERICHOST,
        )
    };
    if rc != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    CStr::from_bytes_until_nul(&buf)
        .ok()
        .and_then(|s| s.to_str().ok().map(String::from))
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// A list from a successful getifaddrs(3), null when empty.
struct Interfaces(*mut Interface);
impl Interfaces {
    fn iter(&self) -> impl Iterator<Item = &Interface> {
        let mut next = self.0.cast_const();
        std::iter::from_fn(move || {
            // SAFETY: each pointer is null or a node of the list, which self keeps live and
            // unmodified.
            let entry = unsafe { next.as_ref() }?;
            next = entry.next;
            Some(entry)
        })
    }
}
impl Drop for Interfaces {
    fn drop(&mut self) {
        // SAFETY: self owns the list, and iter's borrows have ended.
        unsafe { freeifaddrs(self.0) }
    }
}

/// The two bytes that identify a socket address's family. Linux, macOS, and
/// FreeBSD start an address with them.
///
/// # Safety
/// `socket` must point to a live socket address.
unsafe fn family(socket: *const c_void) -> u32 {
    // SAFETY: the caller vouches for the address, which is longer than two bytes, and a
    // byte array needs no alignment.
    u16::from_ne_bytes(unsafe { socket.cast::<[u8; 2]>().read() }).into()
}

/// The configured addresses in the host's order, without the loopback
/// interface and IPv6 link-local addresses (hostname(1), -I).
pub fn interface_addresses() -> io::Result<Vec<IpAddr>> {
    let all = network_interfaces()?.into_iter().filter(listed);
    Ok(all.map(|entry| entry.address).collect())
}

/// The address and the network mask of each interface that is up, but for the
/// loopback interface. Link-local addresses are among them.
pub fn networks() -> io::Result<Vec<(IpAddr, IpAddr)>> {
    let on = |entry: &NetworkInterface| entry.up && !entry.loopback;
    let all = network_interfaces()?.into_iter().filter(on);
    Ok(all.map(|entry| (entry.address, entry.mask)).collect())
}

/// The addresses of all interfaces, in the host's order.
pub fn network_interfaces() -> io::Result<Vec<NetworkInterface>> {
    // Take each family and length from the resolver's own records instead of
    // declaring family numbers.
    // Each entry is two whole words on purpose. The pinned compiler packs a
    // smaller family and a length into one register on x86-64 without clearing
    // the padding between them, which spoils the length.
    let mut families: Vec<[u32; 2]> = Vec::new();
    for literal in [c"127.0.0.1", c"::1"] {
        let found = answers(literal)?;
        let entry = found.iter().next().ok_or(io::ErrorKind::NotFound)?;
        // SAFETY: a getaddrinfo(3) node has a socket address, live while found is.
        families.push([unsafe { family(entry.socket) }, entry.len]);
    }
    let mut head = ptr::null_mut();
    // SAFETY: getifaddrs(3) writes one pointer to head.
    checked(unsafe { getifaddrs(&mut head) })?;
    let list = Interfaces(head);
    let mut found = Vec::new();
    for entry in list.iter().filter(|entry| !entry.address.is_null()) {
        // SAFETY: a non-null address is a socket address, live while list is.
        let kind = unsafe { family(entry.address) };
        let Some(&[_, len]) = families.iter().find(|f| f[0] == kind) else {
            continue;
        };
        // SAFETY: the address is live while list is, and an address of this family has the
        // length the resolver gave.
        let address = unsafe { numeric(entry.address, len) }?;
        let whole = match address {
            IpAddr::V4(_) => IpAddr::from([0xff; 4]),
            IpAddr::V6(_) => IpAddr::from([0xff; 16]),
        };
        // SAFETY: a non-null mask is a socket address, live while list is, and one of this
        // family has the same length.
        let mask = unsafe {
            if entry.mask.is_null() || family(entry.mask) != kind {
                whole
            } else {
                numeric(entry.mask, len)?
            }
        };
        // SAFETY: getifaddrs(3) names each entry with a terminated string, live while list
        // is.
        let name = unsafe { CStr::from_ptr(entry.name) };
        found.push(NetworkInterface {
            name: crate::os_string(name.to_bytes().to_vec()),
            up: entry.flags & abi::IFF_UP != 0,
            loopback: entry.flags & abi::IFF_LOOPBACK != 0,
            address,
            mask,
        });
    }
    Ok(found)
}

/// Whether something is at the other end of an interface, if it can tell: SIOCGIFMEDIA.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
fn is_connected(socket: &std::os::fd::OwnedFd, name: &[u8]) -> Option<bool> {
    use std::os::fd::AsRawFd;
    // struct ifmediareq: the name, and then as words what is set, a mask, and the state. A
    // count of 0 asks for no list.
    const SIZE: usize = if cfg!(target_os = "macos") { 44 } else { 48 };
    const SIOCGIFMEDIA: usize = 0xc000_6938 | SIZE << 16;
    const KNOWN: u32 = 1;
    const ACTIVE: u32 = 2;
    // SAFETY: the signature is that of ioctl(2).
    unsafe extern "C" {
        fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
    }
    let mut record = [0u64; 6];
    let mut bytes = [0u8; 48];
    bytes[..15].get_mut(..name.len())?.copy_from_slice(name);
    for (word, part) in record.iter_mut().zip(bytes.chunks_exact(8)) {
        *word = u64::from_ne_bytes(*part.first_chunk()?);
    }
    // SAFETY: the request says how many bytes the kernel reads and writes, which the live and
    // aligned record has, and there is no address in it.
    let done = unsafe { ioctl(socket.as_raw_fd(), SIOCGIFMEDIA as _, record.as_mut_ptr()) };
    let state = record[3] as u32;
    (done != -1 && state & KNOWN != 0).then_some(state & ACTIVE != 0)
}

/// The name of each interface with its flags, and whether something is at its other end, in the
/// host's order.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub fn interface_flags() -> io::Result<Vec<(Vec<u8>, u32, Option<bool>)>> {
    const AF_INET: i32 = 2;
    const SOCK_DGRAM: i32 = 2;
    let socket = crate::numbers::open_socket(AF_INET, SOCK_DGRAM, 0)?;
    let mut head = ptr::null_mut();
    // SAFETY: getifaddrs(3) writes one pointer to head.
    checked(unsafe { getifaddrs(&mut head) })?;
    let list = Interfaces(head);
    let mut found: Vec<(Vec<u8>, u32, Option<bool>)> = Vec::new();
    for entry in list.iter() {
        // SAFETY: getifaddrs(3) names each entry with a terminated string, live while list
        // is.
        let name = unsafe { CStr::from_ptr(entry.name) }.to_bytes();
        if found.iter().all(|(known, ..)| known != name) {
            found.push((name.to_vec(), entry.flags, is_connected(&socket, name)));
        }
    }
    Ok(found)
}

/// What an interface has moved since it came up.
#[cfg(target_os = "freebsd")]
pub struct Traffic {
    pub name: Vec<u8>,
    pub index: u32,
    /// As the host numbers them.
    pub flags: u32,
    pub mtu: u32,
    /// Bytes, packets, errors, and packets dropped: those received, then those sent.
    pub moved: [[u64; 4]; 2],
    /// Packets received that were for a group.
    pub multicast: u64,
    pub collisions: u64,
}

/// The counters of each interface, in the host's order. getifaddrs(3) has them in
/// the struct if_data of an entry whose address is a link's.
#[cfg(target_os = "freebsd")]
pub fn interface_traffic() -> io::Result<Vec<Traffic>> {
    const AF_LINK: u32 = 18;
    // struct if_data has its length in the two bytes at 6, and its MTU in the four at 8. Its
    // counters are the 64-bit words from ifi_ipackets, at 24. The address, a struct
    // sockaddr_dl, has the number of the interface in the two bytes at 2.
    const LENGTH: usize = 6;
    const COUNTERS: usize = 24;
    let mut head = ptr::null_mut();
    // SAFETY: getifaddrs(3) writes one pointer to head.
    checked(unsafe { getifaddrs(&mut head) })?;
    let list = Interfaces(head);
    let mut found = Vec::new();
    for entry in list.iter() {
        // SAFETY: a non-null address is a socket address, live while list is. The family is
        // the second of its first two bytes.
        let link = !entry.address.is_null() && unsafe { family(entry.address) } >> 8 == AF_LINK;
        if !link || entry.data.is_null() {
            continue;
        }
        let data = entry.data.cast::<u8>();
        // SAFETY: the data of a link is a struct if_data, live while list is, which starts
        // with eight single bytes, the length among them.
        let length = u16::from_ne_bytes(unsafe { data.add(LENGTH).cast::<[u8; 2]>().read() });
        if usize::from(length) < COUNTERS + size_of::<[u64; 11]>() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        // SAFETY: the structure is longer than that, and four bytes need no alignment.
        let mtu = u32::from_ne_bytes(unsafe { data.add(8).cast::<[u8; 4]>().read() });
        // SAFETY: the address is one of a link, which has these two bytes after its first two.
        let index = unsafe { entry.address.cast::<u8>().add(2).cast::<[u8; 2]>().read() };
        // SAFETY: the structure is as long as that, so it has the eleven words, and any
        // bytes are integers.
        let counters = unsafe { data.add(COUNTERS).cast::<[u64; 11]>().read_unaligned() };
        // Packets and errors received, those sent, collisions, bytes received and
        // sent, packets for a group received and sent, and those dropped.
        let [
            packets, errors, sent, failed, collisions,
            bytes, bytes_sent, multicast, _, dropped, dropped_sent,
        ] = counters;
        // SAFETY: getifaddrs(3) names each entry with a terminated string, live while list
        // is.
        let name = unsafe { CStr::from_ptr(entry.name) };
        found.push(Traffic {
            name: name.to_bytes().to_vec(),
            index: u16::from_ne_bytes(index).into(),
            flags: entry.flags,
            mtu,
            moved: [
                [bytes, packets, errors, dropped],
                [bytes_sent, sent, failed, dropped_sent],
            ],
            multicast,
            collisions,
        });
    }
    Ok(found)
}

/// A loopback interface can carry addresses outside 127/8, so ask its flag.
fn listed(entry: &NetworkInterface) -> bool {
    entry.up
        && !entry.loopback
        && !matches!(entry.address, IpAddr::V6(v6) if v6.is_unicast_link_local())
}

#[test]
fn loopback_interfaces_are_not_listed() {
    let entry = |up, loopback, address: &str| NetworkInterface {
        name: "x".into(),
        up,
        loopback,
        address: address.parse().unwrap(),
        mask: address.parse().unwrap(),
    };
    assert!(listed(&entry(true, false, "192.0.2.7")));
    assert!(!listed(&entry(false, false, "192.0.2.7")));
    assert!(!listed(&entry(true, true, "192.0.2.7")));
    assert!(!listed(&entry(true, false, "fe80::1")));
}

/// The addresses of one kind alone, so that the resolver asks for no other. std's
/// ToSocketAddrs always asks for both. The words of an error are those that std has.
#[cfg(not(target_os = "linux"))]
pub fn resolve_family(name: &[u8], port: u16, six: bool) -> io::Result<Vec<SocketAddr>> {
    // The number of the family is in the resolver's own record of an address.
    let own = answers(if six { c"::1" } else { c"127.0.0.1" })?;
    let family = own.iter().next().map_or(0, |entry| entry.family);
    let hints = Address {
        family,
        ..Address::default()
    };
    let found = lookup(&CString::new(name)?, &hints).map_err(|code| {
        // SAFETY: gai_strerror(3) takes any number and returns a terminated
        // string that stays. Std keeps its own call of it to itself.
        let why = unsafe { CStr::from_ptr(gai_strerror(code)) }.to_string_lossy();
        io::Error::other(format!("failed to lookup address information: {why}"))
    })?;
    let mut addresses = Vec::new();
    for entry in found.iter() {
        // SAFETY: a getaddrinfo(3) node has a socket address of the length it records, live
        // while found is.
        let text = unsafe { written(entry.socket, entry.len) }?;
        let (ip, zone) = text.split_once('%').unwrap_or((&text, "0"));
        let address = match ip.parse().map_err(|_| io::ErrorKind::InvalidData)? {
            IpAddr::V4(ip) => SocketAddr::from((ip, port)),
            // macOS writes an IPv4 address so for a host without an IPv6 one.
            IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some() => continue,
            IpAddr::V6(ip) => {
                let index = zone.parse().or_else(|_| {
                    crate::icmp6::interface_index(zone.as_bytes())
                })?;
                SocketAddrV6::new(ip, port, 0, index).into()
            }
        };
        if !addresses.contains(&address) {
            addresses.push(address);
        }
    }
    Ok(addresses)
}

/// std's ToSocketAddrs requires UTF-8 and omits the canonical name.
#[cfg(not(target_os = "linux"))]
pub fn resolve_host(name: &[u8]) -> io::Result<(Vec<u8>, Vec<IpAddr>)> {
    let answers = answers(&CString::new(name)?)?;
    let mut canonical = name.to_vec();
    let mut addresses = Vec::new();
    for (index, entry) in answers.iter().enumerate() {
        if index == 0 && !entry.canonical.is_null() {
            // SAFETY: a canonical name is a terminated string, live while answers is.
            canonical = unsafe { CStr::from_ptr(entry.canonical) }
                .to_bytes()
                .to_vec();
        }
        // SAFETY: a getaddrinfo(3) node has a socket address of the length it records, live
        // while answers is.
        let address = unsafe { numeric(entry.socket, entry.len) }?;
        if !addresses.contains(&address) {
            addresses.push(address);
        }
    }
    Ok((canonical, addresses))
}
