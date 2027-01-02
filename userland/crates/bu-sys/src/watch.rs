//! inotify(7) on one directory, for the names that come and go in it, and on files that
//! grow. A host without it refuses as unsupported.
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
    const MODIFY: u32 = 0x2;
    const ATTRIB: u32 = 0x4;
    const MOVED_FROM: u32 = 0x40;
    const MOVED_TO: u32 = 0x80;
    const CREATE: u32 = 0x100;
    const DELETE: u32 = 0x200;
    const DELETE_SELF: u32 = 0x400;
    const MOVE_SELF: u32 = 0x800;
    const MASK_ADD: u32 = 0x2000_0000;

    pub struct Watch(File);
    impl Watch {
        pub fn new(directory: &Path) -> io::Result<Self> {
            let watch = Self::empty()?;
            watch.add(directory, CREATE | DELETE)?;
            Ok(watch)
        }
        fn empty() -> io::Result<Self> {
            // SAFETY: the call takes an integer, and makes a new descriptor.
            let file =
                unsafe { descriptor(call(number::INOTIFY_INIT1, [CLOEXEC, 0, 0, 0, 0, 0])) }?;
            Ok(Self(file.into()))
        }
        fn add(&self, path: &Path, mask: u32) -> io::Result<()> {
            let path = CString::new(path.as_os_str().as_bytes())?;
            let file = self.0.as_raw_fd() as usize;
            let args = [file, path.as_ptr() as usize, mask as usize, 0, 0, 0];
            // SAFETY: the path is a terminated string for this call.
            unsafe { call(number::INOTIFY_ADD_WATCH, args) }?;
            Ok(())
        }
        pub fn file(&self) -> BorrowedFd<'_> {
            self.0.as_fd()
        }
        /// The next events, in room for the longest name and more than one of them.
        fn read<'a>(&mut self, data: &'a mut [u8; 4096]) -> io::Result<&'a [u8]> {
            loop {
                match self.0.read(data) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    other => return Ok(&data[..other?]),
                }
            }
        }
        pub fn next(&mut self) -> io::Result<Vec<(Change, Vec<u8>)>> {
            Ok(events(self.read(&mut [0; 4096])?))
        }
    }

    pub struct Files(Watch);
    impl Files {
        pub fn new() -> io::Result<Self> {
            Watch::empty().map(Self)
        }
        pub fn add(&self, file: &Path) -> io::Result<()> {
            self.0.add(file, MODIFY | ATTRIB | DELETE_SELF | MOVE_SELF)
        }
        pub fn add_names(&self, directory: &Path) -> io::Result<()> {
            let moved = MOVED_FROM | MOVED_TO;
            self.0.add(directory, CREATE | DELETE | moved | MASK_ADD)
        }
        pub fn file(&self) -> BorrowedFd<'_> {
            self.0.file()
        }
        pub fn next(&mut self) -> io::Result<Vec<Option<Vec<u8>>>> {
            let mut found = vec![];
            each(self.0.read(&mut [0; 4096])?, |mask, name| {
                // The end of a watch and a lost event tell nothing of a name.
                found.push((mask & MODIFY == 0).then(|| name.to_vec()));
            });
            Ok(found)
        }
    }
    /// struct inotify_event: a watch, a mask, a cookie, and the size of the
    /// name after them, which zeros fill.
    fn each(mut data: &[u8], mut event: impl FnMut(u32, &[u8])) {
        while let Some((head, rest)) = data.split_first_chunk::<16>() {
            let word = |at: usize| {
                u32::from_ne_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]])
            };
            let Some((name, rest)) = rest.split_at_checked(word(12) as usize) else {
                break;
            };
            event(word(4), name.split(|&b| b == 0).next().unwrap_or_default());
            data = rest
        }
    }
    fn events(data: &[u8]) -> Vec<(Change, Vec<u8>)> {
        let mut found = vec![];
        each(data, |mask, name| match mask {
            m if m & CREATE != 0 => found.push((Change::Made, name.into())),
            m if m & DELETE != 0 => found.push((Change::Removed, name.into())),
            _ => (),
        });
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

    pub enum Files {}
    impl Files {
        pub fn new() -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }
        pub fn add(&self, _: &Path) -> io::Result<()> {
            match *self {}
        }
        pub fn add_names(&self, _: &Path) -> io::Result<()> {
            match *self {}
        }
        pub fn file(&self) -> BorrowedFd<'_> {
            match *self {}
        }
        pub fn next(&mut self) -> io::Result<Vec<Option<Vec<u8>>>> {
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

/// Files that are watched for new data. The descriptor is ready when something happened.
pub struct Files(host::Files);
impl AsFd for Files {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.file()
    }
}
impl Files {
    pub fn new() -> io::Result<Self> {
        host::Files::new().map(Self)
    }
    /// Watch a file for writes, and for another name or none.
    pub fn add(&self, file: &Path) -> io::Result<()> {
        self.0.add(file)
    }
    /// Watch a directory for names that come and go.
    pub fn add_names(&self, directory: &Path) -> io::Result<()> {
        self.0.add_names(directory)
    }
    /// Wait for the next changes: nothing for data, and else the name in a watched directory,
    /// which is empty for a watched file itself.
    pub fn next(&mut self) -> io::Result<Vec<Option<Vec<u8>>>> {
        self.0.next()
    }
}
