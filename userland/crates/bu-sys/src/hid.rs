//! Devices that speak in the reports of USB's class for human interfaces, for security keys. Linux
//! and Breenix need nothing of this: there, such a device is a file, and /sys describes it.
#[cfg(target_os = "macos")]
mod manager;
#[cfg(target_os = "macos")]
pub use manager::{all, Device};

/// The descriptor of a device's reports: hidraw(4) and uhid(4). After this, both take a report as it
/// is, without a number ahead of it.
#[cfg(target_os = "freebsd")]
pub fn descriptor(file: std::os::fd::BorrowedFd<'_>) -> std::io::Result<Vec<u8>> {
    use std::{io, os::fd::AsRawFd};
    #[repr(C)]
    struct Description {
        data: *mut u8,
        language: u16,
        most: u16,
        size: u16,
        offset: u16,
        config: u8,
        string: u8,
        interface: u8,
        setting: u8,
        endpoint: u8,
        kind: u8,
        reserved: [u8; 8],
    }
    const HIDRAW_GET_REPORT_DESC: std::ffi::c_ulong = 0xc020_5515;
    // SAFETY: the signature is that of ioctl(2).
    unsafe extern "C" {
        fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
    }
    let mut data = vec![0; 4096];
    let mut own = Description {
        data: data.as_mut_ptr(),
        language: 0,
        most: data.len() as u16,
        size: 0,
        offset: 0,
        config: 0,
        string: 0,
        interface: 0,
        setting: 0,
        endpoint: 0,
        kind: 0,
        reserved: [0; 8],
    };
    // SAFETY: the kernel reads and writes the live record, and writes no more than `most` bytes to the
    // live buffer that it names. A driver without this request answers ENOTTY.
    if unsafe { ioctl(file.as_raw_fd(), HIDRAW_GET_REPORT_DESC, &raw mut own) } == -1 {
        return Err(io::Error::last_os_error());
    }
    data.truncate(own.size.into());
    Ok(data)
}
