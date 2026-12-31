//! Network devices whose packets a program reads and writes, where they are not those of
//! `tuntap`: the interfaces utunN of macOS (net/if_utun.h and sys/kern_control.h in its SDK), and
//! tun(4) and tap(4) of FreeBSD.
#[cfg(target_os = "macos")]
use crate::any_socket::{self, Place};
use std::{
    fs::File,
    io,
    os::fd::{AsRawFd, BorrowedFd},
};
#[cfg(target_os = "freebsd")]
use std::{fs::OpenOptions, os::fd::AsFd};

/// The family of IPv6 in the four bytes ahead of an IP packet, with the highest one first. That of
/// IPv4 is 2 on all systems.
#[cfg(target_os = "macos")]
pub const IPV6: u32 = 30;
#[cfg(target_os = "freebsd")]
pub const IPV6: u32 = 28;

// SAFETY: the signature is that of ioctl(2).
unsafe extern "C" {
    fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
}
/// Ask for something whose argument has no address in it, and has the size that is in the request.
fn ask<const N: usize>(
    fd: BorrowedFd<'_>,
    request: usize,
    argument: &mut [u8; N],
) -> io::Result<()> {
    if request >> 16 & 0x1fff != N {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: the kernel reads or writes as many bytes of the live argument as the request says,
    // and that is all of it.
    match unsafe { ioctl(fd.as_raw_fd(), request as _, argument.as_mut_ptr()) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}
/// The name at the start of a record.
fn name(record: &[u8]) -> Vec<u8> {
    let name = record.split(|&b| b == 0).next();
    name.unwrap_or_default().to_vec()
}

/// The interface utunN, or one with a number that the system chooses, and its name. Each packet has
/// its family ahead. The interface is gone when the last copy of the file is closed.
#[cfg(target_os = "macos")]
pub fn open(unit: Option<u32>) -> io::Result<(File, Vec<u8>)> {
    const AF_SYSTEM: i32 = 32;
    const SOCK_DGRAM: i32 = 2;
    const SYSPROTO_CONTROL: i32 = 2;
    const AF_SYS_CONTROL: u16 = 2;
    const UTUN_CONTROL_NAME: &[u8] = b"com.apple.net.utun_control";
    const CTLIOCGINFO: usize = 0xc064_4e03;
    const UTUN_OPT_IFNAME: i32 = 2;
    // SAFETY: the signature is that of getsockopt(2).
    unsafe extern "C" {
        fn getsockopt(fd: i32, level: i32, option: i32, value: *mut u8, size: *mut u32) -> i32;
    }
    let socket = any_socket::open(AF_SYSTEM, SOCK_DGRAM, SYSPROTO_CONTROL)?;
    let file = File::from(socket);
    let fd = std::os::fd::AsFd::as_fd(&file);
    // struct ctl_info: a number, which is the answer, and a name.
    let mut info = [0; 100];
    info[4..4 + UTUN_CONTROL_NAME.len()].copy_from_slice(UTUN_CONTROL_NAME);
    ask(fd, CTLIOCGINFO, &mut info)?;
    // struct sockaddr_ctl: its size, the family, the kind, that number, the unit, and five numbers
    // that are zero. The unit is one more than the number of the interface, and 0 is for any.
    let unit = match unit {
        None => 0,
        Some(unit) => unit.checked_add(1).ok_or(io::ErrorKind::InvalidInput)?,
    };
    let mut rest = [0; 30];
    rest[..2].copy_from_slice(&AF_SYS_CONTROL.to_ne_bytes());
    rest[2..6].copy_from_slice(&info[..4]);
    rest[6..10].copy_from_slice(&unit.to_ne_bytes());
    let place = Place::new(AF_SYSTEM as u16, &rest).ok_or(io::ErrorKind::InvalidInput)?;
    any_socket::set_remote(fd, &place)?;
    let mut own = [0; 16];
    let mut size = own.len() as u32;
    // SAFETY: the kernel writes no more than `size` bytes to the live buffer, and the size to the
    // live number.
    let done = unsafe {
        getsockopt(
            fd.as_raw_fd(),
            SYSPROTO_CONTROL,
            UTUN_OPT_IFNAME,
            own.as_mut_ptr(),
            &raw mut size,
        )
    };
    match done {
        0 => Ok((file, name(&own))),
        _ => Err(io::Error::last_os_error()),
    }
}

/// The device tunN, or tapN for whole frames, or the first of them that nobody uses, and the name of
/// its interface. The system makes new ones for root alone, so that anybody else gets one that is
/// there and that its owner lets them open. An IP packet has its family ahead, and a frame has nothing. The interface stays
/// when the file is closed, and is down then.
#[cfg(target_os = "freebsd")]
pub fn open(frames: bool, unit: Option<u32>) -> io::Result<(File, Vec<u8>)> {
    /// For a tap device it has the same number and is called TAPGIFNAME.
    const TUNGIFNAME: usize = 0x4020_745d;
    const TUNSIFHEAD: usize = 0x8004_7460;
    let kind = if frames { "tap" } else { "tun" };
    let open = |unit: &str| {
        let path = format!("/dev/{kind}{unit}");
        OpenOptions::new().read(true).write(true).open(path)
    };
    let file = match unit {
        Some(unit) => open(&unit.to_string())?,
        None => open("").or_else(|error| {
            let there = std::fs::read_dir("/dev").into_iter().flatten().flatten();
            let number = |name: std::ffi::OsString| {
                let digits = name.to_str()?.strip_prefix(kind)?;
                digits.parse::<u32>().ok()
            };
            let mut there: Vec<u32> = there.filter_map(|one| number(one.file_name())).collect();
            there.sort_unstable();
            let mut own = there.iter().filter_map(|unit| open(&unit.to_string()).ok());
            own.next().ok_or(error)
        })?,
    };
    // struct ifreq.
    let mut request = [0; 32];
    ask(file.as_fd(), TUNGIFNAME, &mut request)?;
    if !frames {
        ask(file.as_fd(), TUNSIFHEAD, &mut 1i32.to_ne_bytes())?;
    }
    Ok((file, name(&request[..16])))
}
