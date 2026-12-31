//! POSIX shared memory, semaphores, and message queues, by name.
//!
//! On Linux and Breenix the first two are files. shm_overview(7) says that
//! memory NAME is /dev/shm/NAME, and sem_overview(7) that semaphore NAME is
//! /dev/shm/sem.NAME. They are made and removed as files here, because the C
//! library that this program is linked with is not the system's, and it leaves
//! the "sem." out: no other program would find the semaphore. macOS and FreeBSD
//! keep them elsewhere, so there the C library's calls do it. A queue has
//! system calls of its own on Linux and Breenix, and no other host here has any.
use crate::calls::{call, descriptor, number};
use std::{
    ffi::CString,
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Named {
    Memory,
    Queue,
    Semaphore,
}

/// Make an object, or keep the one that has the name. `size` is what memory
/// then has, and a new semaphore has the value 0. The umask applies to `mode`.
pub fn create(kind: Named, name: &[u8], size: u64, mode: u32) -> io::Result<()> {
    match kind {
        Named::Memory => host::memory(name, mode)?.set_len(size),
        Named::Semaphore => host::semaphore(name, mode),
        Named::Queue => queue(name, Some(mode)),
    }
}

/// Take the name away. The object is gone once nothing uses it.
pub fn remove(kind: Named, name: &[u8]) -> io::Result<()> {
    match kind {
        Named::Queue => queue(name, None),
        _ => host::remove(kind, name),
    }
}

/// mq_open(3): a name starts with a slash, which the system calls leave out.
fn bare(name: &[u8]) -> io::Result<CString> {
    let name = name.strip_prefix(b"/").ok_or(io::ErrorKind::InvalidInput)?;
    Ok(CString::new(name)?)
}

/// How a queue opens that may not be there yet.
#[derive(Clone, Copy, Default, Debug)]
pub struct Making {
    pub mode: u32,
    /// Fail when the queue is there already.
    pub is_new: bool,
    /// The most messages that it holds, and the most bytes of one, unless they are the usual ones.
    pub limits: Option<(i64, i64)>,
}

/// A message queue that is open, whose descriptor wait_ready can wait for (mq_overview(7)). Nothing
/// here waits: a queue without a message, or without room, is ErrorKind::WouldBlock.
#[derive(Debug)]
pub struct Queue(OwnedFd);
impl Queue {
    pub fn open(name: &[u8], reads: bool, writes: bool, making: Option<Making>) -> io::Result<Self> {
        let name = bare(name)?;
        // O_CLOEXEC and O_NONBLOCK, then O_CREAT and O_EXCL (open(2)).
        let mut flags = 0o2000000 | 0o4000 | if writes { 1 + usize::from(reads) } else { 0 };
        let mut record = [0i64; 8];
        let (mut mode, mut limits) = (0, 0);
        if let Some(making) = making {
            flags |= 0o100 | if making.is_new { 0o200 } else { 0 };
            mode = making.mode as usize;
            if let Some((messages, size)) = making.limits {
                [record[1], record[2]] = [messages, size];
                limits = record.as_ptr() as usize;
            }
        }
        let address = name.as_ptr() as usize;
        // SAFETY: the call reads the terminated name and, unless the pointer is null, the struct
        // mq_attr of mq_getattr(3): four longs, in a record with room for the four that follow
        // them. Both live through the call, which returns a new descriptor.
        unsafe { descriptor(call(number::MQ_OPEN, [address, flags, mode, limits, 0, 0])) }.map(Self)
    }
    /// The most bytes of a message, and how many messages there are now.
    pub fn state(&self) -> io::Result<(usize, usize)> {
        let mut record = [0i64; 8];
        let place = record.as_mut_ptr() as usize;
        // SAFETY: mq_getsetattr(2) writes a struct mq_attr, which the record has room for, and a
        // null pointer in place of new attributes changes nothing.
        unsafe { call(number::MQ_GETSETATTR, [self.0.as_raw_fd() as usize, 0, place, 0, 0, 0]) }?;
        Ok((record[2].max(0) as usize, record[3].max(0) as usize))
    }
    /// Take the oldest message of the highest priority. BUFFER needs room for the longest one.
    pub fn receive(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let (place, size) = (buffer.as_mut_ptr() as usize, buffer.len());
        // SAFETY: the call writes at most SIZE bytes to the buffer. The null pointers stand for a
        // priority that nobody asks for and for no limit of time.
        unsafe { call(number::MQ_TIMEDRECEIVE, [self.0.as_raw_fd() as usize, place, size, 0, 0, 0]) }
    }
    pub fn send(&self, message: &[u8], priority: u32) -> io::Result<()> {
        let (place, size) = (message.as_ptr() as usize, message.len());
        let words = [self.0.as_raw_fd() as usize, place, size, priority as usize, 0, 0];
        // SAFETY: the call reads SIZE bytes of the message. The null pointer stands for no limit
        // of time.
        unsafe { call(number::MQ_TIMEDSEND, words) }.map(drop)
    }
}
impl AsFd for Queue {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// mq_open(2) with a mode, and mq_unlink(2) without one.
fn queue(name: &[u8], mode: Option<u32>) -> io::Result<()> {
    let name = bare(name)?;
    let address = name.as_ptr() as usize;
    let Some(mode) = mode else {
        // SAFETY: the call reads the terminated name, which lives through it.
        return unsafe { call(number::MQ_UNLINK, [address, 0, 0, 0, 0, 0]) }.map(|_| ());
    };
    // O_RDWR, O_CREAT, and O_CLOEXEC (open(2)).
    let flags = 0o2 | 0o100 | 0o2000000;
    // SAFETY: the call reads the terminated name, which lives through it, and returns a
    // new descriptor. The null attributes stand for the defaults.
    unsafe { descriptor(call(number::MQ_OPEN, [address, flags, mode as usize, 0, 0, 0])) }.map(drop)
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod host {
    use super::*;
    use crate::OpenFlags;
    use std::{
        ffi::OsStr,
        fs::{self, File, OpenOptions},
        io::Write,
        os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
        path::{Path, PathBuf},
    };

    const FOLDER: &str = "/dev/shm";

    /// The file of an object. Its name may start with slashes, and has no
    /// other.
    fn file(kind: Named, name: &[u8]) -> Option<PathBuf> {
        let start = name.iter().position(|&b| b != b'/')?;
        let name = &name[start..];
        let bad = name.contains(&b'/') || kind == Named::Memory && matches!(name, b"." | b"..");
        let prefix: &[u8] = if kind == Named::Semaphore { b"sem." } else { b"" };
        (!bad).then(|| Path::new(FOLDER).join(OsStr::from_bytes(&[prefix, name].concat())))
    }

    /// Open the file itself, and never what a link there leads to.
    fn options() -> OpenOptions {
        let mut options = File::options();
        options.read(true).write(true).custom_flags((OpenFlags::NOFOLLOW | OpenFlags::NONBLOCK) as i32);
        options
    }

    pub fn memory(name: &[u8], mode: u32) -> io::Result<File> {
        let path = file(Named::Memory, name).ok_or(io::ErrorKind::InvalidInput)?;
        options().create(true).truncate(false).mode(mode).open(path).map_err(|e| match e.kind() {
            io::ErrorKind::IsADirectory => io::ErrorKind::InvalidInput.into(),
            _ => e,
        })
    }

    pub fn semaphore(name: &[u8], mode: u32) -> io::Result<()> {
        let path = file(Named::Semaphore, name).ok_or(io::ErrorKind::InvalidInput)?;
        match options().open(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            found => return found.map(drop),
        }
        // Another program must never open one that is not complete yet, so it
        // gets its name last.
        let mut random = [0; 8];
        crate::random_bytes(&mut random)?;
        let new = Path::new(FOLDER).join(format!("sem.new-{:016x}", u64::from_ne_bytes(random)));
        let mut made = options().create_new(true).mode(mode).open(&new)?;
        // The sem_t of a 64-bit Debian, as sem_open(3) leaves it there: the value, how
        // many wait, and the flag of a semaphore that processes share.
        let mut content = [0; 32];
        content[8] = 0x80;
        let result = made.write_all(&content).and_then(|()| fs::hard_link(&new, &path));
        fs::remove_file(&new)?;
        match result {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => options().open(&path).map(drop),
            result => result,
        }
    }

    pub fn remove(kind: Named, name: &[u8]) -> io::Result<()> {
        fs::remove_file(file(kind, name).ok_or(io::ErrorKind::NotFound)?)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
mod host {
    use super::*;
    use std::{
        ffi::{c_char, c_void},
        fs::File,
        os::fd::FromRawFd,
    };

    #[cfg(target_os = "macos")]
    extern "C" {
        fn shm_open(name: *const c_char, flags: i32, ...) -> i32;
    }
    #[cfg(target_os = "freebsd")]
    extern "C" {
        fn shm_open(name: *const c_char, flags: i32, mode: u16) -> i32;
    }
    extern "C" {
        fn shm_unlink(name: *const c_char) -> i32;
        fn sem_open(name: *const c_char, flags: i32, ...) -> *mut c_void;
        fn sem_close(semaphore: *mut c_void) -> i32;
        fn sem_unlink(name: *const c_char) -> i32;
    }
    const RDWR: i32 = 2;
    const CREAT: i32 = 0x200;

    pub fn memory(name: &[u8], mode: u32) -> io::Result<File> {
        let name = CString::new(name)?;
        #[cfg(target_os = "freebsd")]
        let mode = mode as u16;
        // SAFETY: the terminated name lives through the call. macOS takes the
        // mode as a variadic int, and FreeBSD as a mode_t of 16 bits.
        let memory = unsafe { shm_open(name.as_ptr(), RDWR | CREAT, mode) };
        if memory < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the new descriptor is owned here alone.
        Ok(unsafe { File::from_raw_fd(memory) })
    }

    pub fn semaphore(name: &[u8], mode: u32) -> io::Result<()> {
        let name = CString::new(name)?;
        // SAFETY: the terminated name lives through the call. The mode and the
        // value are the variadic arguments that sem_open(3) reads after CREAT.
        let semaphore = unsafe { sem_open(name.as_ptr(), CREAT, mode, 0u32) };
        // SEM_FAILED is -1 on macOS, and null on FreeBSD.
        if semaphore.is_null() || semaphore as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the semaphore is open, and nothing uses it after this.
        crate::os::posix::checked(unsafe { sem_close(semaphore) })
    }

    pub fn remove(kind: Named, name: &[u8]) -> io::Result<()> {
        let name = CString::new(name)?;
        // SAFETY: both calls read the terminated name, which lives through them.
        crate::os::posix::checked(unsafe {
            if kind == Named::Semaphore { sem_unlink(name.as_ptr()) } else { shm_unlink(name.as_ptr()) }
        })
    }
}
