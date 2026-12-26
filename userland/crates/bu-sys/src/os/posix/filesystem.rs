//! Keep native filesystem records inside the host backend.
use super::{abi, checked};
use crate::FsStatus;
use std::{
    ffi::{c_char, CString, OsStr},
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
};

// statvfs(3) supplies the POSIX sizes. statfs(2) additionally gives
// the native type and two-word ID. See volume_fields and mounted_volumes.
extern "C" {
    #[cfg(not(target_os = "freebsd"))]
    fn statvfs(path: *const c_char, buf: *mut abi::Vfs) -> i32;
    #[cfg(not(target_os = "freebsd"))]
    fn fstatvfs(fd: i32, buf: *mut abi::Vfs) -> i32;
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86_64"),
        link_name = "statfs$INODE64"
    )]
    #[cfg_attr(
        not(all(target_os = "macos", target_arch = "x86_64")),
        link_name = "statfs"
    )]
    fn path_status(path: *const c_char, buf: *mut abi::StatFs) -> i32;
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86_64"),
        link_name = "fstatfs$INODE64"
    )]
    #[cfg_attr(
        not(all(target_os = "macos", target_arch = "x86_64")),
        link_name = "fstatfs"
    )]
    fn fd_status(fd: i32, buf: *mut abi::StatFs) -> i32;
}

enum Location<'a> {
    Path(CString),
    Fd(BorrowedFd<'a>),
}

pub fn statfs(path: &Path) -> io::Result<FsStatus> {
    Location::Path(CString::new(path.as_os_str().as_bytes())?).status()
}

pub fn fstatfs(fd: BorrowedFd<'_>) -> io::Result<FsStatus> {
    Location::Fd(fd).status()
}

impl Location<'_> {
    #[cfg(target_os = "macos")]
    fn name_limit(&self, reported: u64) -> i64 {
        // statvfs(3) recommends pathconf(2). On /dev getconf NAME_MAX
        // reports 31 while statvfs reports 255. See volume_fields.
        extern "C" {
            fn pathconf(path: *const u8, name: i32) -> i64;
            fn fpathconf(fd: i32, name: i32) -> i64;
        }
        let selector = crate::os::config::PC
            .iter()
            .find(|row| row.0 == "NAME_MAX")
            .and_then(|row| row.2)
            .expect("macOS NAME_MAX selector");
        // SAFETY: pathconf(2) only reads the terminated path, which self keeps
        // alive, and fpathconf(2) takes two integers. Std has no path limits.
        let limit = unsafe {
            match self {
                Self::Path(p) => pathconf(p.as_ptr().cast(), selector),
                Self::Fd(fd) => fpathconf(fd.as_raw_fd(), selector),
            }
        };
        if limit < 0 {
            reported as i64
        } else {
            limit
        }
    }

    fn native(&self) -> io::Result<abi::StatFs> {
        let mut buf = MaybeUninit::zeroed();
        // SAFETY: the call reads the terminated path or a borrowed descriptor
        // and writes one record of the host's layout to the private buffer.
        // Std does not report filesystem status.
        checked(unsafe {
            match self {
                Self::Path(p) => path_status(p.as_ptr(), buf.as_mut_ptr()),
                Self::Fd(fd) => fd_status(fd.as_raw_fd(), buf.as_mut_ptr()),
            }
        })?;
        // SAFETY: StatFs holds only integers and byte arrays, so the zeroed
        // record was valid before the call filled it. Core has no safe
        // zeroed value.
        Ok(unsafe { buf.assume_init() })
    }

    fn status(&self) -> io::Result<FsStatus> {
        let native = self.native()?;
        #[cfg(not(target_os = "freebsd"))]
        let sizes = {
            let mut buf = MaybeUninit::zeroed();
            // SAFETY: the call reads the terminated path or a borrowed
            // descriptor and writes one record of the host's layout to the
            // private buffer. Std does not report filesystem status.
            checked(unsafe {
                match self {
                    Self::Path(p) => statvfs(p.as_ptr(), buf.as_mut_ptr()),
                    Self::Fd(fd) => fstatvfs(fd.as_raw_fd(), buf.as_mut_ptr()),
                }
            })?;
            // SAFETY: Vfs holds only integers, so the zeroed record was valid
            // before the call filled it. Core has no safe zeroed value.
            let sizes: abi::Vfs = unsafe { buf.assume_init() };
            sizes
        };
        #[cfg(target_os = "freebsd")]
        let sizes = &native;
        #[cfg(target_os = "linux")]
        let counts = &sizes;
        #[cfg(not(target_os = "linux"))]
        let counts = &native;
        #[cfg(target_os = "linux")]
        let kind = native.kind;
        #[cfg(not(target_os = "linux"))]
        let kind = i64::from(native.kind);
        #[cfg(target_os = "freebsd")]
        let (available, free_files) = (counts.bavail.max(0) as u64, counts.ffree.max(0) as u64);
        #[cfg(not(target_os = "freebsd"))]
        let (available, free_files) = (counts.bavail, counts.ffree);
        Ok(FsStatus {
            #[cfg(not(target_os = "linux"))]
            f_fstypename: native.name,
            f_type: kind,
            f_fsid: native.fsid,
            f_bsize: sizes.bsize as i64,
            f_frsize: sizes.frsize as i64,
            #[cfg(target_os = "macos")]
            f_namelen: self.name_limit(sizes.namemax),
            #[cfg(not(target_os = "macos"))]
            f_namelen: sizes.namemax as i64,
            f_flags: sizes.flags as i64,
            f_blocks: counts.blocks,
            f_bfree: counts.bfree,
            f_bavail: available,
            f_files: counts.files,
            f_ffree: free_files,
        })
    }
}

#[cfg(not(target_os = "linux"))]
fn field(bytes: &[u8]) -> &OsStr {
    OsStr::from_bytes(bytes.split(|&b| b == 0).next().unwrap())
}

/// Resolve firmlinks and nested mounts using the volume containing the file.
#[cfg(not(target_os = "linux"))]
pub fn mount_target(path: &Path) -> io::Result<std::ffi::OsString> {
    let record = Location::Path(CString::new(path.as_os_str().as_bytes())?).native()?;
    Ok(field(&record.target).to_owned())
}

impl FsStatus {
    /// Native type name, when available without reading the mount table.
    pub fn type_name(&self) -> Option<&OsStr> {
        #[cfg(target_os = "linux")]
        match self.f_type {
            abi::PROC_MAGIC => Some(OsStr::new("proc")),
            abi::TMPFS_MAGIC => Some(OsStr::new("tmpfs")),
            abi::OVERLAY_MAGIC => Some(OsStr::new("overlay")),
            _ => None,
        }
        #[cfg(not(target_os = "linux"))]
        Some(field(&self.f_fstypename))
    }
}

#[cfg(not(target_os = "linux"))]
pub fn mounts() -> io::Result<Vec<crate::Mount>> {
    // getfsstat(2), mounted_volumes. The list is this call's own: getmntinfo(3) keeps one for the
    // whole process on FreeBSD. On a Mac with an x86-64 processor, a call without the suffix
    // writes an older and shorter record.
    #[cfg(target_os = "macos")]
    type Size = i32;
    #[cfg(target_os = "freebsd")]
    type Size = i64;
    extern "C" {
        #[cfg_attr(
            all(target_os = "macos", target_arch = "x86_64"),
            link_name = "getfsstat$INODE64"
        )]
        fn getfsstat(records: *mut abi::StatFs, size: Size, flags: i32) -> i32;
    }
    let count = |found: i32| usize::try_from(found).map_err(|_| io::Error::last_os_error());
    // SAFETY: without room for a record, the call only counts. Std does not list mounts.
    let mut room = count(unsafe { getfsstat(std::ptr::null_mut(), 0, abi::MNT_NOWAIT) })? + 4;
    let records = loop {
        let mut records = Vec::<abi::StatFs>::with_capacity(room);
        let size = Size::try_from(room * size_of::<abi::StatFs>()).map_err(io::Error::other)?;
        // SAFETY: the call writes whole records, as many as the size has room for, to the memory
        // that the list has reserved.
        let found = count(unsafe { getfsstat(records.as_mut_ptr(), size, abi::MNT_NOWAIT) })?;
        // A full list may lack a volume that was mounted since.
        if found < room {
            // SAFETY: the call wrote as many records as it says, which is less than `room`.
            unsafe { records.set_len(found) };
            break records;
        }
        room *= 2;
    };
    Ok(records
        .iter()
        .map(|m| crate::Mount {
            source: field(&m.source).to_owned(),
            target: field(&m.target).to_owned(),
            kind: field(&m.name).to_owned(),
        })
        .collect())
}
