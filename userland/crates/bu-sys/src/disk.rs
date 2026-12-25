//! Linux LP64 mount(2) and blockdev(8) requests on both supported architectures.
//! macOS and FreeBSD take neither Linux's mount flags and option string nor
//! its block-device requests, so there both refuse as unsupported.
#[cfg(target_os = "breenix")]
use libbreenix::syscall::{nr, raw};
#[cfg(any(target_os = "breenix", target_os = "linux"))]
use std::{
    ffi::CString,
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
};
use std::{ffi::OsStr, io, os::fd::BorrowedFd};

#[cfg(not(any(target_os = "breenix", target_os = "linux")))]
pub fn attach(_: &OsStr, _: &OsStr, _: &OsStr, _: u64, _: &OsStr) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(target_os = "breenix")]
fn result(ret: u64) -> io::Result<()> {
    if (ret as i64) < 0 {
        Err(io::Error::from_raw_os_error(-(ret as i32)))
    } else {
        Ok(())
    }
}

#[cfg(any(target_os = "breenix", target_os = "linux"))]
pub fn attach(
    source: &OsStr,
    target: &OsStr,
    kind: &OsStr,
    flags: u64,
    data: &OsStr,
) -> io::Result<()> {
    let s = CString::new(source.as_bytes())?;
    let t = CString::new(target.as_bytes())?;
    let k = CString::new(kind.as_bytes())?;
    let d = CString::new(data.as_bytes())?;
    let ptr = if data.is_empty() {
        std::ptr::null()
    } else {
        d.as_ptr()
    };
    #[cfg(target_os = "breenix")]
    {
        // The UFS mount ABI takes a descriptor pointer, never a string.
        if kind == "ufs" && !ptr.is_null() {
            return Err(io::Error::other("ufs requires a filesystem daemon"));
        }
        // SAFETY: all C strings and the optional string data live across the call.
        result(unsafe {
            raw::syscall5(
                nr::MOUNT,
                s.as_ptr() as u64,
                t.as_ptr() as u64,
                k.as_ptr() as u64,
                flags,
                ptr as u64,
            )
        })
    }
    #[cfg(target_os = "linux")]
    {
        use std::ffi::c_char;
        extern "C" {
            fn mount(
                s: *const c_char,
                t: *const c_char,
                k: *const c_char,
                f: u64,
                d: *const c_char,
            ) -> i32;
        }
        // SAFETY: mount borrows the terminated strings only for the duration of the call.
        if unsafe { mount(s.as_ptr(), t.as_ptr(), k.as_ptr(), flags, ptr) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// The requests of <linux/fs.h> that blockdev(8) makes.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum Block {
    SetReadOnly = 0x125d,
    ReadOnly = 0x125e,
    Reread = 0x125f,
    /// In units of 512 bytes, as a long.
    Sectors = 0x1260,
    Flush = 0x1261,
    SetReadAhead = 0x1262,
    ReadAhead = 0x1263,
    SetFileReadAhead = 0x1264,
    FileReadAhead = 0x1265,
    MostSectors = 0x1267,
    Sector = 0x1268,
    LeastRequest = 0x1278,
    BestRequest = 0x1279,
    /// The one with a sign: -1 for a device that is not aligned at all.
    Misalignment = 0x127a,
    PhysicalSector = 0x127b,
    DiscardZeroes = 0x127c,
    SetBlockSize = 0x4008_1271,
    Zone = 0x8004_1284,
    BlockSize = 0x8008_1270,
    Size = 0x8008_1272,
    Sequence = 0x8008_1280,
}
impl Block {
    /// Read a value, or make the device read-only.
    pub fn apply(self, file: BorrowedFd<'_>) -> io::Result<u64> {
        self.send(file, 1).map(|value| value as u64)
    }
    #[cfg(not(any(target_os = "breenix", target_os = "linux")))]
    pub fn send(self, _: BorrowedFd<'_>, _: i32) -> io::Result<i64> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// Make the request with `value`, which only the ones that set something use, and
    /// return what it reads.
    #[cfg(any(target_os = "breenix", target_os = "linux"))]
    pub fn send(self, file: BorrowedFd<'_>, value: i32) -> io::Result<i64> {
        // The requests transfer a short, an int, a long, or a u64.
        // Both Breenix targets and their Linux counterparts are little-endian.
        let mut word = u64::from(value as u32);
        let fd = file.as_raw_fd();
        let arg = match self {
            Self::Reread | Self::Flush => 0,
            Self::SetReadAhead | Self::SetFileReadAhead => value as u32 as usize,
            _ => &raw mut word as usize,
        };
        #[cfg(target_os = "breenix")]
        // SAFETY: only the fixed requests above can be sent. Each takes a plain number, or
        // the address of the live, aligned word, which holds the longest transfer.
        result(unsafe { raw::syscall3(nr::IOCTL, fd as u64, self as u64, arg as u64) })?;
        #[cfg(target_os = "linux")]
        {
            extern "C" {
                fn ioctl(fd: i32, request: usize, ...) -> i32;
            }
            // SAFETY: only the fixed requests above can be sent. Each takes a plain number,
            // or the address of the live, aligned word, which holds the longest transfer.
            if unsafe { ioctl(fd, self as usize, arg) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(match self {
            Self::Misalignment => i64::from(word as i32),
            _ => word as i64,
        })
    }
}

/// Have the kernel give a mounted ext2, ext3, or ext4 volume more blocks:
/// EXT4_IOC_RESIZE_FS of the kernel's admin guide for ext4, on any file in it.
#[cfg(not(any(target_os = "breenix", target_os = "linux")))]
pub fn grow_ext4(_: BorrowedFd<'_>, _: u64) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
#[cfg(any(target_os = "breenix", target_os = "linux"))]
pub fn grow_ext4(file: BorrowedFd<'_>, blocks: u64) -> io::Result<()> {
    // _IOW('f', 16, __u64)
    const RESIZE_FS: usize = 0x4008_6610;
    let fd = file.as_raw_fd();
    let arg = &raw const blocks as usize;
    #[cfg(target_os = "breenix")]
    // SAFETY: the request reads the live, aligned number that it gets the address of.
    return result(unsafe { raw::syscall3(nr::IOCTL, fd as u64, RESIZE_FS as u64, arg as u64) });
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn ioctl(fd: i32, request: usize, ...) -> i32;
        }
        // SAFETY: the request reads the live, aligned number that it gets the address of.
        if unsafe { ioctl(fd, RESIZE_FS, arg) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
