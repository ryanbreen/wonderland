//! Breenix system and process state used by the basic commands.
#[cfg(target_os = "breenix")]
use std::io;

#[cfg(target_os = "breenix")]
extern "C" {
    fn uname(fields: *mut [[u8; 65]; 6]) -> i32;
}

#[cfg(target_os = "breenix")]
pub fn system_fields() -> io::Result<[std::ffi::OsString; 6]> {
    let mut fields = [[0; 65]; 6];
    // SAFETY: uname(2) writes six 65-byte fields to the exclusive array.
    if unsafe { uname(&mut fields) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fields.map(|bytes| {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        std::os::unix::ffi::OsStringExt::from_vec(bytes[..end].to_vec())
    }))
}

/// The addresses and the network masks of each interface that is up, but for
/// the loopback interface.
#[cfg(target_os = "breenix")]
pub fn networks() -> io::Result<Vec<(std::net::IpAddr, std::net::IpAddr)>> {
    let on = |entry: &crate::NetworkInterface| entry.up && !entry.loopback;
    let all = network_interfaces()?.into_iter().filter(on);
    Ok(all.map(|entry| (entry.address, entry.mask)).collect())
}

/// The configured addresses without the loopback interface and IPv6 link-local
/// addresses (hostname(1), -I).
#[cfg(target_os = "breenix")]
pub fn interface_addresses() -> io::Result<Vec<std::net::IpAddr>> {
    use std::net::IpAddr;
    let near = |ip: &IpAddr| matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local());
    let all = networks()?.into_iter().map(|(address, _)| address);
    Ok(all.filter(|address| !near(address)).collect())
}

/// The addresses of all interfaces, the ones of IPv4 first.
#[cfg(target_os = "breenix")]
pub fn network_interfaces() -> io::Result<Vec<crate::NetworkInterface>> {
    use libbreenix::{
        error::Error,
        netdev::{self, InterfaceRequest},
        types::Fd,
    };
    use std::os::fd::AsRawFd;
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))?;
    let fd = Fd::from_raw(socket.as_raw_fd() as u64);
    let os_error = |Error::Os(errno)| io::Error::from_raw_os_error(errno as i32);
    // One row more than the kernel has addresses, to see a list that is cut.
    let mut rows = [InterfaceRequest::new(""); 9];
    let count = netdev::configured(fd, &mut rows).map_err(os_error)?;
    if count >= rows.len() {
        return Err(io::Error::other("incomplete interface list"));
    }
    let mut found = Vec::new();
    for row in &mut rows[..count] {
        let address = row.ip();
        netdev::interface(fd, netdev::SIOCGIFFLAGS, row).map_err(os_error)?;
        let flags = row.half();
        netdev::interface(fd, netdev::SIOCGIFNETMASK, row).map_err(os_error)?;
        found.push(crate::NetworkInterface {
            name: row.name().into(),
            up: flags & netdev::IFF_UP != 0,
            loopback: flags & netdev::IFF_LOOPBACK != 0,
            address: address.into(),
            mask: row.ip().into(),
        });
    }
    // No such file means that IPv6 is off.
    let table = std::fs::read_to_string("/proc/net/if_inet6").unwrap_or_default();
    for (name, address, prefix) in table.lines().filter_map(crate::types::v6_row) {
        let mut row = InterfaceRequest::new(name);
        netdev::interface(fd, netdev::SIOCGIFFLAGS, &mut row).map_err(os_error)?;
        let flags = row.half();
        found.push(crate::NetworkInterface {
            name: name.into(),
            up: flags & netdev::IFF_UP != 0,
            loopback: flags & netdev::IFF_LOOPBACK != 0,
            address: address.into(),
            mask: std::net::Ipv6Addr::from_bits(crate::types::v6_mask(prefix)).into(),
        });
    }
    Ok(found)
}

/// sethostname(2) takes a counted byte string. The box libc export is a stub.
#[cfg(target_os = "breenix")]
pub fn set_hostname(name: &[u8]) -> io::Result<()> {
    use libbreenix::syscall::{nr, raw};
    // SAFETY: sethostname(2) only reads name.len() bytes of the live slice.
    let rc =
        unsafe { raw::syscall2(nr::SETHOSTNAME, name.as_ptr() as u64, name.len() as u64) } as i64;
    if rc < 0 {
        return Err(io::Error::from_raw_os_error(-rc as i32));
    }
    Ok(())
}

/// Changes the process-wide mask. Use only in a single-threaded command.
#[cfg(target_os = "breenix")]
pub fn replace_umask(mask: u32) -> u32 {
    crate::numbers::umask(mask)
}

#[cfg(target_os = "breenix")]
pub fn sync_storage() {
    // The box toolchain does not export a C sync entry point.
    // SAFETY: sync(2) takes no arguments and cannot fail.
    unsafe { libbreenix::syscall::raw::syscall0(libbreenix::syscall::nr::SYNC) };
}

/// Wait until a file is on its device: its data alone, or its attributes too.
#[cfg(target_os = "breenix")]
pub fn sync_file(file: &std::fs::File, data: bool) -> io::Result<()> {
    if data { file.sync_data() } else { file.sync_all() }
}

/// Flush the file system that holds an open file.
#[cfg(target_os = "breenix")]
pub fn sync_filesystem(file: std::os::fd::BorrowedFd<'_>) -> io::Result<()> {
    use crate::calls::{call, number};
    use std::os::fd::AsRawFd;
    // SAFETY: syncfs(2) takes only the descriptor, which `file` keeps open.
    unsafe { call(number::SYNCFS, [file.as_raw_fd() as usize, 0, 0, 0, 0, 0]) }.map(drop)
}

#[cfg(target_os = "breenix")]
pub fn processor_count(all: bool) -> usize {
    if !all {
        // This follows the caller's affinity, as the rust-std suite checks.
        if let Ok(count) = std::thread::available_parallelism() {
            return count.get();
        }
    }
    cpuinfo_count().max(1)
}

#[cfg(any(target_os = "breenix", target_os = "linux"))]
pub(crate) fn cpuinfo_count() -> usize {
    std::fs::read_to_string("/proc/cpuinfo")
        .unwrap_or_default()
        .lines()
        .filter(|line| {
            line.split_once(':')
                .is_some_and(|(key, _)| key.trim() == "processor")
        })
        .count()
}
