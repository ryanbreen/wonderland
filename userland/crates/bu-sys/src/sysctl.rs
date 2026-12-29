//! sysctl(3) on FreeBSD, where the kernel publishes its tables.
use std::{ffi::CStr, io};

extern "C" {
    fn sysctl(
        mib: *const i32,
        count: u32,
        old: *mut u8,
        old_len: *mut usize,
        new: *const u8,
        new_len: usize,
    ) -> i32;
    fn sysctlnametomib(name: *const std::ffi::c_char, mib: *mut i32, count: *mut usize) -> i32;
}

/// A variable of any size, read whole. The size is asked for first, and a
/// table that grows between the two calls is asked for again (ENOMEM).
pub(crate) fn read(mib: &[i32]) -> io::Result<Vec<u8>> {
    const ENOMEM: i32 = 12;
    let ask = |old: *mut u8, len: &mut usize| {
        // SAFETY: sysctl(3) reads mib.len() integers and writes at most `len`
        // bytes at `old`, which is null or a private buffer of that size. A
        // null new value changes nothing.
        let status = unsafe {
            sysctl(mib.as_ptr(), mib.len() as u32, old, len, std::ptr::null(), 0)
        };
        if status < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    };
    for _ in 0..8 {
        let mut len = 0;
        ask(std::ptr::null_mut(), &mut len)?;
        // Room for the entries that a busy table gains meanwhile.
        len += len / 8 + 64;
        let mut value = vec![0; len];
        match ask(value.as_mut_ptr(), &mut len) {
            Ok(()) => {
                value.truncate(len);
                return Ok(value);
            }
            Err(e) if e.raw_os_error() == Some(ENOMEM) => (),
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from_raw_os_error(ENOMEM))
}

/// The numbers of a name.
pub(crate) fn mib(name: &CStr) -> io::Result<Vec<i32>> {
    let (mut mib, mut count) = ([0; 24], 24);
    // SAFETY: sysctlnametomib(3) reads the terminated name and writes at most
    // `count` integers to the private array.
    if unsafe { sysctlnametomib(name.as_ptr(), mib.as_mut_ptr(), &mut count) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(mib[..count].to_vec())
}

pub(crate) fn named(name: &CStr) -> io::Result<Vec<u8>> {
    read(&mib(name)?)
}

/// The routes of one family, as the messages of route(4). The kernel gives them to any user.
pub fn route_table(six: bool) -> io::Result<Vec<u8>> {
    const CTL_NET: i32 = 4;
    const PF_ROUTE: i32 = 17;
    const NET_RT_DUMP: i32 = 1;
    let family = if six { 28 } else { 2 };
    read(&[CTL_NET, PF_ROUTE, 0, family, NET_RT_DUMP, 0])
}

/// The counters of a protocol of the network, whole.
pub fn network_counters(name: &str) -> io::Result<Vec<u8>> {
    let name = std::ffi::CString::new(name)?;
    named(&name)
}

/// An unsigned integer variable of 4 or 8 bytes.
pub(crate) fn number(name: &CStr) -> io::Result<u64> {
    let value = named(name)?;
    match value.len() {
        4 => Ok(u32_at(&value, 0).into()),
        8 => Ok(u64_at(&value, 0)),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Give an integer variable of 4 bytes a value.
pub(crate) fn write(name: &CStr, value: i32) -> io::Result<()> {
    let mib = mib(name)?;
    let new = value.to_ne_bytes();
    let none = std::ptr::null_mut();
    // SAFETY: sysctl(3) reads mib.len() integers and the 4 bytes of the new value. Null for the
    // old value asks for nothing back.
    let status = unsafe { sysctl(mib.as_ptr(), mib.len() as u32, none, none.cast(), new.as_ptr(), new.len()) };
    if status < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// The native integer at a byte offset of a record, or 0 past its end.
pub(crate) fn u64_at(record: &[u8], at: usize) -> u64 {
    record
        .get(at..at + 8)
        .map_or(0, |b| u64::from_ne_bytes(b.try_into().unwrap()))
}
pub(crate) fn u32_at(record: &[u8], at: usize) -> u32 {
    record
        .get(at..at + 4)
        .map_or(0, |b| u32::from_ne_bytes(b.try_into().unwrap()))
}
pub(crate) fn u16_at(record: &[u8], at: usize) -> u16 {
    record
        .get(at..at + 2)
        .map_or(0, |b| u16::from_ne_bytes(b.try_into().unwrap()))
}
