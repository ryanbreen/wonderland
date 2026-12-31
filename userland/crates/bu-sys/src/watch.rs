//! inotify(7) on one directory: the names that come and go in it. A host
//! without it refuses as unsupported.
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
    path::Path,
};

/// What happened to a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Made,
    Removed,
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod host {
    use super::{Change, Path};
    use crate::calls::{call, descriptor, number};
    use std::ffi::CString;
    use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::{fs::File, io, io::Read};

    const CLOEXEC: usize = 0x80000;
    const CREATE: u32 = 0x100;
    const DELETE: u32 = 0x200;

    pub struct Watch(File);
    impl Watch {
        pub fn new(directory: &Path) -> io::Result<Self> {
            let path = CString::new(directory.as_os_str().as_bytes())?;
            // SAFETY: the call takes an integer, and makes a new descriptor.
            let file =
                unsafe { descriptor(call(number::INOTIFY_INIT1, [CLOEXEC, 0, 0, 0, 0, 0])) }?;
            let mask = (CREATE | DELETE) as usize;
            let args = [
                file.as_raw_fd() as usize,
                path.as_ptr() as usize,
                mask,
                0,
                0,
                0,
            ];
            // SAFETY: the path is a terminated string for this call.
            unsafe { call(number::INOTIFY_ADD_WATCH, args) }?;
            Ok(Self(file.into()))
        }
        pub fn file(&self) -> BorrowedFd<'_> {
            self.0.as_fd()
        }
        pub fn next(&mut self) -> io::Result<Vec<(Change, Vec<u8>)>> {
            // Room for the longest name, and more than one event.
            let mut data = [0; 4096];
            let n = loop {
                match self.0.read(&mut data) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    other => break other?,
                }
            };
            Ok(events(&data[..n]))
        }
    }
    /// struct inotify_event: a watch, a mask, a cookie, and the size of the
    /// name after them, which zeros fill.
    fn events(mut data: &[u8]) -> Vec<(Change, Vec<u8>)> {
        let mut found = vec![];
        while let Some((head, rest)) = data.split_first_chunk::<16>() {
            let word = |at: usize| {
                u32::from_ne_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]])
            };
            let Some((name, rest)) = rest.split_at_checked(word(12) as usize) else {
                break;
            };
            let name = name.split(|&b| b == 0).next().unwrap_or_default();
            match word(4) {
                m if m & CREATE != 0 => found.push((Change::Made, name.into())),
                m if m & DELETE != 0 => found.push((Change::Removed, name.into())),
                _ => (),
            }
            data = rest
        }
        found
    }
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
mod host {
    use super::{Change, Path};
    use std::{io, os::fd::BorrowedFd};

    pub enum Watch {}
    impl Watch {
        pub fn new(_: &Path) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }
        pub fn file(&self) -> BorrowedFd<'_> {
            match *self {}
        }
        pub fn next(&mut self) -> io::Result<Vec<(Change, Vec<u8>)>> {
            match *self {}
        }
    }
}

/// A directory whose names are watched. Its descriptor is ready when something happened.
pub struct Watch(host::Watch);
impl AsFd for Watch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.file()
    }
}
impl Watch {
    pub fn new(directory: &Path) -> io::Result<Self> {
        host::Watch::new(directory).map(Self)
    }
    /// Wait for the next changes.
    pub fn next(&mut self) -> io::Result<Vec<(Change, Vec<u8>)>> {
        self.0.next()
    }
}
