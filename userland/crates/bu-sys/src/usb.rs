//! Requests to a USB device through its node below /dev/bus/usb, as Linux's
//! usbfs documentation describes them (Documentation/driver-api/usb/usb.rst).
use std::{io, os::fd::BorrowedFd};

/// The eight bytes that start a control transfer: request type, request,
/// value, index, and length, the last three little endian.
pub type Setup = [u8; 8];

/// Longest wait for one answer.
#[cfg(target_os = "linux")]
const PATIENCE_MS: u32 = 5000;

/// Send a control request that reads, and return how many bytes came back.
/// The length in `setup` is replaced by that of `answer`.
#[cfg(target_os = "linux")]
pub fn control_read(fd: BorrowedFd<'_>, setup: Setup, answer: &mut [u8]) -> io::Result<usize> {
    use std::os::fd::AsRawFd;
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
    let request = 0xc000_5500 | (std::mem::size_of::<Transfer>() as u32) << 16;
    // SAFETY: the structure has the layout of usbdevfs_ctrltransfer. Its data
    // pointer is live and writable for `length` bytes, which is at most the
    // length of `answer`, and the call ends before either borrow does.
    let got = unsafe { ioctl(fd.as_raw_fd(), request as _, &mut transfer as *mut Transfer) };
    usize::try_from(got).map_err(|_| io::Error::last_os_error())
}

/// Reserve an interface that no driver uses, which the kernel requires before
/// a request to the interface. `false` releases it.
#[cfg(target_os = "linux")]
pub fn claim_interface(fd: BorrowedFd<'_>, interface: u8, claim: bool) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut number = u32::from(interface);
    // USBDEVFS_CLAIMINTERFACE and USBDEVFS_RELEASEINTERFACE
    let request: u32 = if claim { 0x8004_550f } else { 0x8004_5510 };
    // SAFETY: both requests read one unsigned int, live during the call.
    if unsafe { ioctl(fd.as_raw_fd(), request as _, &mut number as *mut u32) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
extern "C" {
    fn ioctl(fd: i32, request: usize, ...) -> i32;
}

#[cfg(not(target_os = "linux"))]
pub fn control_read(_: BorrowedFd<'_>, _: Setup, _: &mut [u8]) -> io::Result<usize> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(target_os = "linux"))]
pub fn claim_interface(_: BorrowedFd<'_>, _: u8, _: bool) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
