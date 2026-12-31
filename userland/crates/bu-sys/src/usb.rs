//! Requests to a USB device through its node below /dev/bus/usb, as Linux's
//! usbfs documentation describes them (Documentation/driver-api/usb/usb.rst).
//! Breenix takes the same ones.
use std::{io, os::fd::BorrowedFd};

/// The eight bytes that start a control transfer: request type, request,
/// value, index, and length, the last three little endian.
pub type Setup = [u8; 8];

/// Longest wait for one answer.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const PATIENCE_MS: u32 = 5000;

/// Send a control request that reads, and return how many bytes came back.
/// The length in `setup` is replaced by that of `answer`.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn control_read(fd: BorrowedFd<'_>, setup: Setup, answer: &mut [u8]) -> io::Result<usize> {
    #[repr(C)]
    struct Transfer {
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        length: u16,
        timeout: u32,
        data: *mut u8,
    }
    if setup[0] & 0x80 == 0 {
        // A request toward the device would read from `answer`, and could
        // change the device. No caller has one.
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut transfer = Transfer {
        request_type: setup[0],
        request: setup[1],
        value: u16::from_le_bytes([setup[2], setup[3]]),
        index: u16::from_le_bytes([setup[4], setup[5]]),
        length: answer.len().min(4096) as u16,
        timeout: PATIENCE_MS,
        data: answer.as_mut_ptr(),
    };
    // USBDEVFS_CONTROL, _IOWR('U', 0, struct usbdevfs_ctrltransfer)
    let request = 0xc000_5500 | std::mem::size_of::<Transfer>() << 16;
    // SAFETY: the structure has the layout of usbdevfs_ctrltransfer. Its data
    // pointer is live and writable for `length` bytes, which is at most the
    // length of `answer`, and the call ends before either borrow does.
    unsafe { crate::calls::ioctl(fd, request, &raw mut transfer as usize) }
}

/// Reserve an interface that no driver uses, which the kernel requires before
/// a request to the interface. `false` releases it.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn claim_interface(fd: BorrowedFd<'_>, interface: u8, claim: bool) -> io::Result<()> {
    let number = u32::from(interface);
    // USBDEVFS_CLAIMINTERFACE and USBDEVFS_RELEASEINTERFACE
    let request = if claim { 0x8004_550f } else { 0x8004_5510 };
    // SAFETY: both requests read one unsigned int, live during the call.
    unsafe { crate::calls::ioctl(fd, request, &raw const number as usize) }.map(drop)
}

/// The longest transfer that usbfs takes at once.
pub const BULK: usize = 16384;

/// Move data through a bulk pipe of an interface that this file has reserved,
/// and return how many bytes went. The highest bit of `endpoint` says which
/// way: with it the device fills `data`, and without it gets them.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn bulk(
    fd: BorrowedFd<'_>,
    endpoint: u8,
    data: &mut [u8],
    wait: std::time::Duration,
) -> io::Result<usize> {
    #[repr(C)]
    struct Transfer {
        endpoint: u32,
        length: u32,
        timeout: u32,
        data: *mut u8,
    }
    let mut transfer = Transfer {
        endpoint: endpoint.into(),
        length: data.len().min(BULK) as u32,
        // 0 would wait without an end.
        timeout: wait.as_millis().clamp(1, 1 << 30) as u32,
        data: data.as_mut_ptr(),
    };
    // USBDEVFS_BULK, _IOWR('U', 2, struct usbdevfs_bulktransfer)
    let request = 0xc000_5502 | std::mem::size_of::<Transfer>() << 16;
    // SAFETY: the structure has the layout of usbdevfs_bulktransfer. Its data
    // pointer is live, readable, and writable for `length` bytes, which is at
    // most the length of `data`, and the call ends before either borrow does.
    unsafe { crate::calls::ioctl(fd, request, &raw mut transfer as usize) }
}

/// Whether this system has such nodes.
pub const HERE: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn bulk(
    _: BorrowedFd<'_>,
    _: u8,
    _: &mut [u8],
    _: std::time::Duration,
) -> io::Result<usize> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn control_read(_: BorrowedFd<'_>, _: Setup, _: &mut [u8]) -> io::Result<usize> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn claim_interface(_: BorrowedFd<'_>, _: u8, _: bool) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
