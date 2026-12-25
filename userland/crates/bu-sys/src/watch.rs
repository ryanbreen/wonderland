//! inotify(7) on one directory: the names that come and go in it. A host
//! without it refuses as unsupported.
use std::{io, path::Path};

/// What happened to a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Made,
    Removed,
}

#[cfg(target_os = "linux")]
mod host {
    use super::{Change, Path};
    use std::ffi::{c_char, CString};
    use std::os::{fd::AsRawFd, fd::FromRawFd, unix::ffi::OsStrExt};
    use std::{fs::File, io, io::Read};

    extern "C" {
        fn inotify_init1(flags: i32) -> i32;
        fn inotify_add_watch(fd: i32, path: *const c_char, mask: u32) -> i32;
    }
    const CLOEXEC: i32 = 0x80000;
    const CREATE: u32 = 0x100;
    const DELETE: u32 = 0x200;

    pub struct Watch(File);
    impl Watch {
        pub fn new(directory: &Path) -> io::Result<Self> {
            let path = CString::new(directory.as_os_str().as_bytes())?;
            // SAFETY: inotify_init1(2) takes one flag.
            let fd = unsafe { inotify_init1(CLOEXEC) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the descriptor is new, and nothing else owns it.
            let file = unsafe { File::from_raw_fd(fd) };
            // SAFETY: the path is a terminated string for this call.
            let watch =
                unsafe { inotify_add_watch(file.as_raw_fd(), path.as_ptr(), CREATE | DELETE) };
            match watch {
                -1 => Err(io::Error::last_os_error()),
                _ => Ok(Self(file)),
            }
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
#[cfg(not(target_os = "linux"))]
mod host {
    use super::{Change, Path};
    use std::io;

    pub enum Watch {}
    impl Watch {
        pub fn new(_: &Path) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }
        pub fn next(&mut self) -> io::Result<Vec<(Change, Vec<u8>)>> {
            match *self {}
        }
    }
}

/// A directory whose names are watched.
pub struct Watch(host::Watch);
impl Watch {
    pub fn new(directory: &Path) -> io::Result<Self> {
        host::Watch::new(directory).map(Self)
    }
    /// Wait for the next changes.
    pub fn next(&mut self) -> io::Result<Vec<(Change, Vec<u8>)>> {
        self.0.next()
    }
}
