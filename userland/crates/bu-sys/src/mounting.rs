//! Linux's mount calls that work on descriptors: fsopen(2), fspick(2), fsconfig(2),
//! fsmount(2), open_tree(2), move_mount(2), and mount_setattr(2), for mount and umount.
//!
//! Unlike mount(2), they say in words what a file system refuses, change only the flags
//! that they are given, and can prepare a mount before anyone sees it. The flags and
//! numbers are those of the manual pages and of the rust-lang libc crate. Another host
//! answers ENOSYS.
#[cfg(target_os = "linux")]
use crate::calls::number;
use crate::calls::{call, shared};
use std::{
    ffi::{CString, OsStr},
    fs::File,
    io::{self, Read},
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
};

/// The flags of a mount, as mount_setattr(2) has them.
pub mod attribute {
    pub const READ_ONLY: u64 = 0x1;
    pub const NO_SUID: u64 = 0x2;
    pub const NO_DEVICES: u64 = 0x4;
    pub const NO_EXEC: u64 = 0x8;
    /// The bits that hold which access times are kept. None of them is relatime.
    pub const ACCESS_TIME: u64 = 0x70;
    pub const NO_ACCESS_TIME: u64 = 0x10;
    pub const STRICT_ACCESS_TIME: u64 = 0x20;
    pub const NO_DIRECTORY_ACCESS_TIME: u64 = 0x80;
    pub const NO_SYMLINKS: u64 = 0x20_0000;
}
const ID_MAPPED: u64 = 0x10_0000;

const AT_FDCWD: usize = -100isize as usize;
const AT_SYMLINK_NOFOLLOW: usize = 0x100;
const AT_NO_AUTOMOUNT: usize = 0x800;
const AT_EMPTY_PATH: usize = 0x1000;
const AT_RECURSIVE: usize = 0x8000;
const CLOSE_ON_EXEC: usize = 0o2_000_000;

fn text(text: &OsStr) -> io::Result<CString> {
    Ok(CString::new(text.as_bytes())?)
}

/// Own the descriptor a call returned.
///
/// # Safety
/// `result` must come from a call that has just made a new descriptor.
unsafe fn descriptor(result: io::Result<usize>) -> io::Result<OwnedFd> {
    // SAFETY: the descriptor is new, so nothing else owns it.
    result.map(|fd| unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// A file system that is being set up, or changed.
pub struct Context(File);

impl Context {
    /// Begin a new one of this type: fsopen(2).
    pub fn new(kind: &OsStr) -> io::Result<Self> {
        let kind = text(kind)?;
        let args = [kind.as_ptr() as usize, 1, 0, 0, 0, 0];
        // SAFETY: the call reads the terminated name, which outlives it, and returns a new
        // descriptor.
        unsafe { descriptor(call(shared::FSOPEN, args)) }.map(|fd| Self(fd.into()))
    }

    /// Change the one that is mounted at `target`: fspick(2).
    pub fn of(target: &OsStr) -> io::Result<Self> {
        let target = text(target)?;
        // FSPICK_CLOEXEC and FSPICK_NO_AUTOMOUNT.
        let args = [AT_FDCWD, target.as_ptr() as usize, 1 | 4, 0, 0, 0];
        // SAFETY: the call reads the terminated path, which outlives it, and returns a new
        // descriptor.
        unsafe { descriptor(call(shared::FSPICK, args)) }.map(|fd| Self(fd.into()))
    }

    fn configure(&self, command: usize, key: usize, value: usize) -> io::Result<()> {
        let args = [self.0.as_raw_fd() as usize, command, key, value, 0, 0];
        // SAFETY: the callers below pass null, or terminated strings that outlive the call,
        // which only reads them.
        unsafe { call(shared::FSCONFIG, args) }.map(drop)
    }

    /// Set an option, which has a value or none.
    pub fn set(&self, key: &OsStr, value: Option<&OsStr>) -> io::Result<()> {
        let key = text(key)?;
        let value = value.map(text).transpose()?;
        match &value {
            None => self.configure(0, key.as_ptr() as usize, 0),
            Some(value) => self.configure(1, key.as_ptr() as usize, value.as_ptr() as usize),
        }
    }

    /// Make the file system, or find the one that its device has.
    pub fn create(&self) -> io::Result<()> {
        self.configure(6, 0, 0)
    }

    /// Apply the options to a file system that is mounted.
    pub fn reconfigure(&self) -> io::Result<()> {
        self.configure(7, 0, 0)
    }

    /// A mount of the file system that is attached nowhere yet: fsmount(2).
    pub fn mount(&self) -> io::Result<OwnedFd> {
        // FSMOUNT_CLOEXEC.
        let args = [self.0.as_raw_fd() as usize, 1, 0, 0, 0, 0];
        // SAFETY: the call takes a live descriptor and two flag words, and returns a new
        // descriptor.
        unsafe { descriptor(call(shared::FSMOUNT, args)) }
    }

    /// What the kernel has to say, each line with e, w, or i and a space before it, for an
    /// error, a warning, or a note.
    pub fn messages(&self) -> Vec<Vec<u8>> {
        let mut all = Vec::new();
        let mut line = [0; 4096];
        // Each read(2) takes one message, and fails when none is left.
        while let Ok(length @ 1..) = (&self.0).read(&mut line) {
            all.push(line[..length].trim_ascii_end().to_vec());
        }
        all
    }
}

/// A copy of the mount that `path` leads to, or of the tree that is mounted below it as
/// well, which is attached nowhere yet: open_tree(2). `follow` is for a symbolic link.
pub fn copy_tree(path: &OsStr, recursive: bool, follow: bool) -> io::Result<OwnedFd> {
    let path = text(path)?;
    let mut flags = 1 | CLOSE_ON_EXEC | AT_NO_AUTOMOUNT;
    if recursive {
        flags |= AT_RECURSIVE;
    }
    if !follow {
        flags |= AT_SYMLINK_NOFOLLOW;
    }
    let args = [AT_FDCWD, path.as_ptr() as usize, flags, 0, 0, 0];
    // SAFETY: the call reads the terminated path, which outlives it, and returns a new
    // descriptor.
    unsafe { descriptor(call(shared::OPEN_TREE, args)) }
}

/// Attach a tree at `target`: move_mount(2). `follow` is for a symbolic link.
pub fn attach_tree(tree: BorrowedFd<'_>, target: &OsStr, follow: bool) -> io::Result<()> {
    let target = text(target)?;
    // MOVE_MOUNT_F_EMPTY_PATH and MOVE_MOUNT_T_SYMLINKS.
    let flags = 4 | if follow { 0x10 } else { 0 };
    let from = [tree.as_raw_fd() as usize, c"".as_ptr() as usize];
    let args = [
        from[0],
        from[1],
        AT_FDCWD,
        target.as_ptr() as usize,
        flags,
        0,
    ];
    // SAFETY: the call takes a live descriptor and reads two terminated strings, which
    // outlive it.
    unsafe { call(shared::MOVE_MOUNT, args) }.map(drop)
}

/// Turn flags of a mount on and off, of every mount in the tree if `recursive`, and give
/// it the ID mapping of a user namespace: mount_setattr(2).
pub fn set_attributes(
    tree: BorrowedFd<'_>,
    recursive: bool,
    set: u64,
    clear: u64,
    mapping: Option<BorrowedFd<'_>>,
) -> io::Result<()> {
    let namespace = mapping.map_or(0, |fd| fd.as_raw_fd() as u64);
    let set = set | if mapping.is_some() { ID_MAPPED } else { 0 };
    // struct mount_attr: what to set, what to clear, the propagation, and the namespace.
    let record = [set, clear, 0, namespace];
    let flags = AT_EMPTY_PATH | if recursive { AT_RECURSIVE } else { 0 };
    let at = [tree.as_raw_fd() as usize, c"".as_ptr() as usize];
    let args = [
        at[0],
        at[1],
        flags,
        record.as_ptr() as usize,
        size_of_val(&record),
        0,
    ];
    // SAFETY: the call takes live descriptors, and reads an empty string and the live
    // record, whose size it is given.
    unsafe { call(shared::MOUNT_SETATTR, args) }.map(drop)
}

/// The mount at `path`, for `set_attributes`: open(2) with O_PATH.
pub fn mounted_at(path: &OsStr) -> io::Result<OwnedFd> {
    const O_PATH: usize = 0o10_000_000;
    open_below(AT_FDCWD, path, O_PATH, 0)
}

/// openat2(2), which only opens here, so its record has no mode.
fn open_below(below: usize, path: &OsStr, flags: usize, resolve: u64) -> io::Result<OwnedFd> {
    let path = text(path)?;
    // struct open_how: the flags, the mode, and how to look up the path.
    let record = [(flags | CLOSE_ON_EXEC) as u64, 0, resolve];
    let how = record.as_ptr() as usize;
    let args = [
        below,
        path.as_ptr() as usize,
        how,
        size_of_val(&record),
        0,
        0,
    ];
    // SAFETY: the call reads the terminated path and the live record, whose size it is
    // given, and returns a new descriptor. `below` is a live descriptor or AT_FDCWD.
    unsafe { descriptor(call(shared::OPENAT2, args)) }
}

/// A mount of what `path` leads to below the attached mount `top`. No link and no `..` in
/// the path leads out of it.
pub fn part_below(top: BorrowedFd<'_>, path: &OsStr) -> io::Result<OwnedFd> {
    // O_PATH, and RESOLVE_IN_ROOT.
    let found = open_below(top.as_raw_fd() as usize, path, 0o10_000_000, 0x10)?;
    let from = [found.as_raw_fd() as usize, c"".as_ptr() as usize];
    let args = [from[0], from[1], 1 | CLOSE_ON_EXEC | AT_EMPTY_PATH, 0, 0, 0];
    // SAFETY: the call takes a live descriptor and an empty string, and returns a new
    // descriptor.
    unsafe { descriptor(call(shared::OPEN_TREE, args)) }
}

/// Do something in a thread with a copy of the mount namespace, which ends with the thread
/// and the programs that it started. What is mounted there shows up nowhere else.
pub fn apart<R: Send>(work: impl FnOnce() -> io::Result<R> + Send) -> io::Result<R> {
    let there = || {
        crate::namespace::unshare(crate::namespace::NEWNS)?;
        // MS_REC and MS_SLAVE: nothing gets out, and what is unmounted outside goes here too,
        // where it would stay busy otherwise.
        let none = OsStr::new("");
        crate::disk::attach(
            OsStr::new("none"),
            OsStr::new("/"),
            none,
            1 << 14 | 1 << 19,
            none,
        )?;
        work()
    };
    std::thread::scope(|scope| {
        let thread = scope.spawn(there).join();
        thread.unwrap_or_else(|_| Err(io::ErrorKind::Other.into()))
    })
}

/// A mount of what `path` leads to within `tree`, which nobody has seen yet.
///
/// Before Linux 6.15, the kernel copies only from trees that are attached, so this one is
/// attached apart.
pub fn part_of_tree(tree: BorrowedFd<'_>, path: &OsStr) -> io::Result<OwnedFd> {
    apart(|| {
        attach_tree(tree, OsStr::new("/"), true)?;
        part_below(tree, path)
    })
}

/// A user namespace that maps IDs as these lines of uid_map and gid_map ask for
/// (user_namespaces(7)).
///
/// A namespace needs a process at first, which does nothing here and has ended when this
/// returns.
#[cfg(target_os = "linux")]
pub fn user_namespace(users: &str, groups: &str) -> io::Result<File> {
    extern "C" {
        fn pause() -> i32;
    }
    // SIGCHLD, and PR_SET_PDEATHSIG with SIGKILL.
    const CHILD_SIGNAL: usize = 17;
    const FATE: [usize; 6] = [1, 9, 0, 0, 0, 0];
    let flags = crate::namespace::NEWUSER as usize | CHILD_SIGNAL;
    // SAFETY: without CLONE_VM and with no stack, clone(2) copies the process as fork(2)
    // does. The child, which has this thread alone, makes plain system calls until it is
    // killed, and takes no lock and no memory.
    let child = unsafe { call(number::CLONE, [flags, 0, 0, 0, 0, 0]) }?;
    if child == 0 {
        // SAFETY: prctl(2) takes integers here, and pause(2) takes nothing.
        unsafe {
            let _ = call(number::PRCTL, FATE);
            loop {
                pause();
            }
        }
    }
    let map = || {
        let own = |name: &str| format!("/proc/{child}/{name}");
        let write = |name: &str, lines: &str| match lines.is_empty() {
            true => Ok(()),
            // One write(2) has to hold the whole map.
            false => std::fs::write(own(name), lines),
        };
        write("uid_map", users)?;
        write("gid_map", groups)?;
        File::open(own("ns/user"))
    };
    let namespace = map();
    let process = child as i32;
    // The child is ours, and nothing has waited for it.
    crate::os::posix::kill(process, 9)?;
    let mut status = 0i32;
    let args = [child, &raw mut status as usize, 0, 0, 0, 0];
    // SAFETY: the call writes one int to the live local, and reaps only the child above.
    while let Err(e) = unsafe { call(number::WAIT4, args) } {
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
    namespace
}

#[cfg(not(target_os = "linux"))]
pub fn user_namespace(_: &str, _: &str) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}
