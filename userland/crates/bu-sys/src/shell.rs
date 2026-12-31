//! Process, descriptor, and limit calls for the shell. A shell names
//! descriptors by number, as its scripts do, and some of them are closed.
//!
//! A command that uses `fork`, `replace`, or `close` keeps a rule that neither
//! the compiler nor these functions check: a program that breaks it compiles.
//! The documentation of each one states the rule.
#[cfg(not(target_os = "breenix"))]
use super::os;
use super::{flag_word, numbers, signal, FlagWord, Signal, SignalSet};
use std::{
    ffi::{c_char, CStr, CString},
    io,
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::process::ExitStatusExt,
    },
    process::ExitStatus,
    ptr,
};

#[cfg(not(target_os = "breenix"))]
use os::abi as limits;

/// getrlimit(2) numbers of our own kernel, which are Linux's.
#[cfg(target_os = "breenix")]
mod limits {
    pub const RLIMIT_CPU: i32 = 0;
    pub const RLIMIT_FSIZE: i32 = 1;
    pub const RLIMIT_DATA: i32 = 2;
    pub const RLIMIT_STACK: i32 = 3;
    pub const RLIMIT_CORE: i32 = 4;
    pub const RLIMIT_NPROC: i32 = 6;
    pub const RLIMIT_NOFILE: i32 = 7;
    pub const RLIMIT_AS: i32 = 9;
    pub const RLIMIT_RSS: i32 = 5;
    pub const RLIMIT_MEMLOCK: i32 = 8;
    pub const RLIMIT_LOCKS: i32 = 10;
    pub const RLIMIT_SIGPENDING: i32 = 11;
    pub const RLIMIT_MSGQUEUE: i32 = 12;
    pub const RLIMIT_NICE: i32 = 13;
    pub const RLIMIT_RTPRIO: i32 = 14;
    pub const RLIMIT_RTTIME: i32 = 15;
    pub const RLIM_INFINITY: u64 = u64::MAX;
}

#[cfg(target_os = "breenix")]
const F_DUPFD_CLOEXEC: i32 = 1030;
#[cfg(not(target_os = "breenix"))]
use os::abi::F_DUPFD_CLOEXEC;

#[cfg(target_os = "breenix")]
use open_flags::O_CLOEXEC;
#[cfg(target_os = "breenix")]
pub use open_flags::{O_APPEND, O_CREAT, O_EXCL, O_TRUNC};
#[cfg(not(target_os = "breenix"))]
use os::abi::O_CLOEXEC;
#[cfg(not(target_os = "breenix"))]
pub use os::abi::{O_APPEND, O_CREAT, O_EXCL, O_TRUNC};

/// open(2) flags of our own kernel, with Linux's numbers: O_CREAT and the others are the
/// rust-lang libc crate's constants for Linux, the same on x86-64 and ARM64.
#[cfg(target_os = "breenix")]
mod open_flags {
    pub const O_CREAT: u32 = 0o100;
    pub const O_EXCL: u32 = 0o200;
    pub const O_TRUNC: u32 = 0o1000;
    pub const O_APPEND: u32 = 0o2000;
    pub const O_CLOEXEC: u32 = 0o2000000;
}

/// The access modes of open(2). They are numbers, not bits, and the four systems agree on
/// them, as the libc crate's constants for each show.
pub const O_RDONLY: u32 = 0;
pub const O_WRONLY: u32 = 1;
pub const O_RDWR: u32 = 2;

/// The answer of a C call that fails with -1 and `errno`.
fn check(result: i32) -> io::Result<i32> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(result)
}

/// The most bytes to ask for in one call. A longer one is an error on macOS (read(2)
/// there), and the caller of any read or write takes a short count.
const LONGEST: usize = i32::MAX as usize;

/// Read once, and put at most so many bytes behind those that are in `out`. Nobody has to fill
/// that room first.
pub fn read_more(fd: BorrowedFd<'_>, out: &mut Vec<u8>, most: usize) -> io::Result<usize> {
    extern "C" {
        fn read(fd: i32, bytes: *mut u8, count: usize) -> isize;
    }
    let most = most.min(LONGEST);
    out.reserve(most);
    let room = out.spare_capacity_mut();
    // SAFETY: read(2) writes at most `most` bytes, and the vector has reserved as many.
    let done = unsafe { read(fd.as_raw_fd(), room.as_mut_ptr().cast(), most) };
    let count = usize::try_from(done).map_err(|_| io::Error::last_os_error())?;
    // SAFETY: the call wrote as many bytes behind the old end as it says, and never more than
    // `most`.
    unsafe { out.set_len(out.len() + count) };
    Ok(count)
}

/// Read once from a number, which may be closed. Nothing is read ahead, since the next
/// bytes may be a child's, and a signal can interrupt it.
pub fn read(fd: i32, bytes: &mut [u8]) -> io::Result<usize> {
    extern "C" {
        fn read(fd: i32, bytes: *mut u8, count: usize) -> isize;
    }
    let count = bytes.len().min(LONGEST);
    // SAFETY: read(2) writes at most `count` bytes to the exclusive slice, and checks the
    // number.
    let done = unsafe { read(fd, bytes.as_mut_ptr(), count) };
    usize::try_from(done).map_err(|_| io::Error::last_os_error())
}

/// Write once to a number, which may be closed. The count can be short, and a signal can
/// interrupt it.
pub fn write(fd: i32, bytes: &[u8]) -> io::Result<usize> {
    extern "C" {
        fn write(fd: i32, bytes: *const u8, count: usize) -> isize;
    }
    let count = bytes.len().min(LONGEST);
    // SAFETY: write(2) only reads `count` bytes of the live slice, and checks the number.
    let done = unsafe { write(fd, bytes.as_ptr(), count) };
    usize::try_from(done).map_err(|_| io::Error::last_os_error())
}

/// Close the standard descriptors the caller left closed, which std opens at
/// startup.
pub fn close_missing_stdio() {
    crate::stdio::close_missing();
}

pub enum Fork {
    Child,
    Parent(i32),
}

/// Copy the calling process.
///
/// Call this only while the process has one thread, or have the child make only
/// calls that are async-signal-safe. The child gets a copy of the calling thread
/// alone, and a lock that another one held stays locked in it.
pub fn fork() -> io::Result<Fork> {
    extern "C" {
        fn fork() -> i32;
    }
    // SAFETY: fork(2) takes no arguments. Every caller keeps the rule above: with one
    // thread, the child can go on with all of its memory and locks, and with more, it only makes
    // calls that are async-signal-safe.
    Ok(match check(unsafe { fork() })? {
        0 => Fork::Child,
        pid => Fork::Parent(pid),
    })
}

/// Those of the signals with which a terminal ends the processes that use it that also end the
/// caller, as `ends` says.
pub fn endings(ends: impl Fn(Signal) -> bool) -> SignalSet {
    let mut set = SignalSet::default();
    for signal in ENDINGS.into_iter().filter(|signal| ends(*signal)) {
        set.insert(signal);
    }
    set
}
const ENDINGS: [Signal; 3] = [Signal::HUP, Signal::INT, Signal::QUIT];

/// Give a process that this one just started those of the `endings` that came meanwhile. The
/// caller has blocked them since before the start, and `old` is the mask that it had.
///
/// The new process can be in the group too late for a key. If the key ends the caller, that
/// process would live on without it, and keep the pipe of a substitution open. A signal that the
/// caller withstands is not passed on, since somebody can have sent it to the caller alone.
pub fn pass_endings(pid: i32, endings: SignalSet, old: SignalSet) {
    let came = SignalSet(pending().unwrap_or(0) & endings.0 & !old.0);
    for signal in ENDINGS.into_iter().filter(|signal| came.contains(*signal)) {
        // It fails only if the process is gone.
        let _ = signal::kill(pid, signal.number());
    }
}

/// The signals that came and are blocked.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use os::abi::signals::pending;
#[cfg(target_os = "macos")]
use os::posix::pending;
#[cfg(target_os = "breenix")]
fn pending() -> io::Result<u64> {
    let mut bits = 0;
    super::os::signal::sigpending(&mut bits).map_err(super::os_error)?;
    Ok(bits)
}

/// Whether `start` can start a program here.
pub const STARTS: bool = cfg!(not(target_os = "breenix"));

/// Start a program with the descriptors and the signal mask of this process, and
/// return its number. The `endings` that come meanwhile are for it too. Those
/// `defaults` that are ignored here are not ignored there. Std would also reset the
/// mask and SIGPIPE, and cannot pass an entry that is not NAME=VALUE. The system does
/// this without a copy of the memory of the caller.
#[cfg(target_os = "linux")]
pub use start_linux::start;
#[cfg(target_os = "linux")]
#[path = "start_linux.rs"]
mod start_linux;
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn start(
    path: &CStr,
    args: &[CString],
    env: &[CString],
    defaults: SignalSet,
    endings: SignalSet,
) -> io::Result<i32> {
    /// Room for the records of the C library, which are a pointer or have up to 336
    /// bytes for the attributes and up to 128 for a set of signals.
    #[repr(C, align(16))]
    struct Record([u8; 512]);
    /// posix_spawnattr_setflags(3): POSIX_SPAWN_SETSIGDEF and POSIX_SPAWN_SETSIGMASK.
    const FLAGS: i16 = if cfg!(target_os = "freebsd") {
        0x10 | 0x20
    } else {
        0x04 | 0x08
    };
    extern "C" {
        fn posix_spawnattr_init(attributes: *mut Record) -> i32;
        fn posix_spawnattr_destroy(attributes: *mut Record) -> i32;
        fn posix_spawnattr_setflags(attributes: *mut Record, flags: i16) -> i32;
        fn posix_spawnattr_setsigdefault(attributes: *mut Record, set: *const Record) -> i32;
        fn posix_spawnattr_setsigmask(attributes: *mut Record, set: *const Record) -> i32;
        fn posix_spawn(
            pid: *mut i32,
            path: *const c_char,
            actions: *const std::ffi::c_void,
            attributes: *const Record,
            args: *const *const c_char,
            env: *const *const c_char,
        ) -> i32;
    }
    let result = |code: i32| match code {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code)),
    };
    let (args, env) = (pointers(args), pointers(env));
    let mut attributes = Record([0; 512]);
    // sigset_t is one bit for each signal, from the first on.
    let record = |signals: SignalSet| {
        let mut set = Record([0; 512]);
        set.0[..8].copy_from_slice(&signals.0.to_le_bytes());
        set
    };
    // SAFETY: the record is larger than that of each C library, which init fills.
    result(unsafe { posix_spawnattr_init(&mut attributes) })?;
    let old = endings.block()?;
    let (set, mask) = (record(defaults), record(old));
    let mut pid = 0;
    // SAFETY: the records are larger than those of each C library, and init has
    // filled the attributes. posix_spawn(3) reads them, the terminated path, and two
    // null-terminated arrays of terminated strings, which all outlive the call, and
    // writes one number. The attributes are destroyed once, after their last use.
    let code = unsafe {
        posix_spawnattr_setsigdefault(&mut attributes, &set);
        posix_spawnattr_setsigmask(&mut attributes, &mask);
        posix_spawnattr_setflags(&mut attributes, FLAGS);
        let code = posix_spawn(
            &mut pid,
            path.as_ptr(),
            ptr::null(),
            &attributes,
            args.as_ptr(),
            env.as_ptr(),
        );
        posix_spawnattr_destroy(&mut attributes);
        code
    };
    if code == 0 {
        pass_endings(pid, endings, old);
    }
    let _ = old.restore();
    result(code).map(|()| pid)
}
#[cfg(target_os = "breenix")]
pub fn start(
    _: &CStr,
    _: &[CString],
    _: &[CString],
    _: SignalSet,
    _: SignalSet,
) -> io::Result<i32> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Replace the process. Std's exec would also reset the signal mask and
/// SIGPIPE. This returns only on failure.
pub fn execute(path: &CStr, args: &[CString], env: &[CString]) -> io::Error {
    replace_program(path, &Strings::new(args.to_vec()), &Strings::new(env.to_vec()))
}

/// Terminated strings with the null-terminated array of pointers to them that
/// execve(2) reads.
struct Strings {
    pointers: Vec<*const c_char>,
    /// The pointers lead into these, whose bytes stay where they are when the
    /// vector moves.
    _owned: Vec<CString>,
}
impl Strings {
    fn new(owned: Vec<CString>) -> Self {
        let pointers = owned.iter().map(|s| s.as_ptr()).chain([ptr::null()]).collect();
        Self { pointers, _owned: owned }
    }
}

/// The pointers to these strings, and a null pointer behind them.
#[cfg(not(target_os = "breenix"))]
fn pointers(strings: &[CString]) -> Vec<*const c_char> {
    strings.iter().map(|s| s.as_ptr()).chain([ptr::null()]).collect()
}

fn replace_program(path: &CStr, args: &Strings, env: &Strings) -> io::Error {
    extern "C" {
        fn execve(
            path: *const c_char,
            args: *const *const c_char,
            env: *const *const c_char,
        ) -> i32;
    }
    // SAFETY: execve(2) only reads the terminated path and two null-terminated arrays of
    // terminated strings, which outlive the call.
    unsafe { execve(path.as_ptr(), args.pointers.as_ptr(), env.pointers.as_ptr()) };
    io::Error::last_os_error()
}

/// An environment to start a program with, at an address that is known before
/// the execve(2) call.
pub struct Environment {
    strings: Strings,
    path: Option<std::ffi::OsString>,
}

impl Environment {
    /// A copy of this process's environment.
    pub fn current() -> Self {
        Self::new(&std::env::vars_os().collect::<Vec<_>>())
    }

    pub fn new(entries: &[(std::ffi::OsString, std::ffi::OsString)]) -> Self {
        let string = |(name, value): &(std::ffi::OsString, std::ffi::OsString)| {
            let bytes = [name.as_encoded_bytes(), b"=", value.as_encoded_bytes()].concat();
            // The environment and the account files hold no NUL.
            CString::new(bytes).ok()
        };
        Self {
            strings: Strings::new(entries.iter().filter_map(string).collect()),
            path: entries.iter().find(|(name, _)| name == "PATH").map(|(_, value)| value.clone()),
        }
    }

    /// The third argument of the execve(2) calls that `exec` makes.
    pub fn address(&self) -> u64 {
        self.strings.pointers.as_ptr() as u64
    }

    /// Replace the process with the program `words` names, found through this
    /// environment's PATH as execvp(3) finds it. This returns only on failure.
    pub fn exec(&self, words: &[&std::ffi::OsStr]) -> io::Error {
        let Some(name) = words.first().map(|name| name.as_encoded_bytes()) else {
            return io::ErrorKind::NotFound.into();
        };
        let paths = match &self.path {
            _ if name.contains(&b'/') => vec![name.to_vec()],
            _ if name.is_empty() => Vec::new(),
            path => path
                .as_ref()
                .map_or(&b"/bin:/usr/bin"[..], |path| path.as_encoded_bytes())
                .split(|&b| b == b':')
                .map(|dir| if dir.is_empty() { name.to_vec() } else { [dir, b"/", name].concat() })
                .collect(),
        };
        self.exec_first(&paths, words)
    }

    /// Replace the process with the first of the programs `paths` names that
    /// starts. Its arguments are `words`, whose first is its name. This returns
    /// only on failure.
    pub fn exec_first(&self, paths: &[Vec<u8>], words: &[&std::ffi::OsStr]) -> io::Error {
        let string = |bytes: &[u8]| CString::new(bytes).map_err(io::Error::from);
        let args: io::Result<Vec<CString>> = words.iter().map(|word| string(word.as_encoded_bytes())).collect();
        let args = match args {
            Ok(args) => Strings::new(args),
            Err(e) => return e,
        };
        let mut found = io::Error::from_raw_os_error(2);
        for path in paths {
            let error = match string(path) {
                Ok(path) => replace_program(&path, &args, &self.strings),
                Err(e) => return e,
            };
            match error.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {}
                // Go on looking, but report this if nothing else is found.
                io::ErrorKind::PermissionDenied => found = error,
                _ => return error,
            }
        }
        found
    }
}

/// Wait for one child, or for any when `pid` is -1. An empty result means that
/// a child still runs and `hang` was false. With `changes`, a child that stops
/// or continues counts too. A status without a code or a signal means that it
/// continued.
pub fn wait(pid: i32, hang: bool, changes: bool) -> io::Result<Option<(i32, ExitStatus)>> {
    extern "C" {
        fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    }
    // waitpid(2). The four systems share the first two values.
    const WNOHANG: i32 = 1;
    const WUNTRACED: i32 = 2;
    const WCONTINUED: i32 = if cfg!(target_os = "macos") {
        0x10
    } else if cfg!(target_os = "freebsd") {
        4
    } else {
        8
    };
    let hang = if hang { 0 } else { WNOHANG };
    let changes = if changes { WUNTRACED | WCONTINUED } else { 0 };
    let mut status = 0;
    // SAFETY: waitpid(2) writes one i32 to the exclusive local.
    let pid = check(unsafe { waitpid(pid, &mut status, hang | changes) })?;
    Ok((pid != 0).then(|| (pid, ExitStatus::from_raw(status))))
}

/// The process group of the caller.
pub fn own_group() -> i32 {
    numbers::getpgrp()
}

/// Move a process, or the caller if `pid` is 0, into a group. The group 0
/// stands for a new one that the process leads.
pub fn set_group(pid: i32, group: i32) -> io::Result<()> {
    check(numbers::setpgid(pid, group)).map(|_| ())
}

/// The session of a process, or of the caller if `pid` is 0.
pub fn session_of(pid: i32) -> io::Result<i32> {
    #[cfg(target_os = "breenix")]
    return libbreenix::process::getsid(pid)
        .map(|sid| sid.raw() as i32)
        .map_err(|libbreenix::error::Error::Os(errno)| io::Error::from_raw_os_error(errno as i32));
    #[cfg(not(target_os = "breenix"))]
    check(numbers::getsid(pid))
}

/// The foreground group of a terminal, or -1 if `fd` is not our terminal.
pub fn foreground_group(fd: i32) -> i32 {
    // On FreeBSD a pipe answers too, with 0, so ask first whether the
    // descriptor is a terminal.
    #[cfg(target_os = "freebsd")]
    {
        // Std asks only about an open descriptor, and this one may be closed.
        if numbers::isatty(fd) == 0 {
            return -1;
        }
    }
    numbers::tcgetpgrp(fd)
}

/// Put a group in the foreground. A caller in the background stops, unless it
/// blocks or ignores SIGTTOU.
pub(crate) fn set_foreground_group(fd: i32, group: i32) -> io::Result<()> {
    check(numbers::tcsetpgrp(fd, group)).map(|_| ())
}

/// Put a group in the foreground, also from the background.
pub fn give_terminal(fd: i32, group: i32) -> io::Result<()> {
    let mut stops = SignalSet::default();
    stops.insert(Signal::TTOU);
    let old = stops.block()?;
    let result = set_foreground_group(fd, group);
    old.restore()?;
    result
}

/// Open a file, closed on exec. Unlike std, this returns when a signal
/// interrupts it, as it can while a FIFO waits for its other end.
pub fn open(path: &CStr, flags: u32) -> io::Result<OwnedFd> {
    extern "C" {
        fn open(path: *const c_char, flags: i32, ...) -> i32;
    }
    const MODE: u32 = 0o666;
    let flags = (flags | O_CLOEXEC) as i32;
    // SAFETY: open(2) only reads the terminated path, and takes the mode as an
    // integer. Std retries an interrupted call.
    let fd = check(unsafe { open(path.as_ptr(), flags, MODE) })?;
    // SAFETY: the call above returned this new descriptor, so this is its only owner.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Make `to` another name for `from` that stays open across exec.
///
/// `to` must be a number that no `OwnedFd`, `File`, or other std handle of this
/// process has, because it would then use a file that is not its own, unless the
/// owner of that handle asks for it. The standard streams, which std never closes,
/// are free to change.
pub fn replace(from: i32, to: i32) -> io::Result<()> {
    extern "C" {
        fn dup2(from: i32, to: i32) -> i32;
    }
    if from == to {
        // dup2(2) would leave the flag as it is.
        return crate::launch::inherit(from, false);
    }
    // SAFETY: dup2(2) takes two integers and checks both. Every caller keeps the rule
    // above, so no handle gets a file that its owner did not ask for.
    check(unsafe { dup2(from, to) }).map(|_| ())
}

/// Duplicate a descriptor to the first free number from `least` up, closed on
/// exec.
pub fn duplicate(fd: i32, least: i32) -> io::Result<i32> {
    extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    // Our own C library reads the argument as a 64-bit word.
    #[cfg(target_os = "breenix")]
    let least = least as u64;
    // SAFETY: the command takes an integer, not a pointer, and fcntl(2) checks both numbers.
    check(unsafe { fcntl(fd, F_DUPFD_CLOEXEC, least) })
}

/// Scripts can use the numbers 0 to 9 freely, so a shell keeps its own
/// descriptors above them.
pub const FIRST_COPY: i32 = 10;

/// Duplicate a descriptor for the shell itself, out of the way of scripts.
pub fn duplicate_owned(fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    let copy = duplicate(fd.as_raw_fd(), FIRST_COPY)?;
    // SAFETY: the call above returned this new descriptor, so this is its only owner.
    Ok(unsafe { OwnedFd::from_raw_fd(copy) })
}

/// Duplicate a descriptor that the caller names by its number, which may not
/// be open.
pub fn duplicate_number(fd: i32) -> io::Result<OwnedFd> {
    let copy = duplicate(fd, 3)?;
    // SAFETY: the call above returned this new descriptor, so this is its only owner.
    Ok(unsafe { OwnedFd::from_raw_fd(copy) })
}

/// Close a number that this process got as a number, as a shell does for `>&-`.
///
/// No `OwnedFd`, `File`, or other std handle that this process still uses or drops
/// may have it, because that would close the number again, whatever file has it by
/// then.
pub fn close(fd: i32) {
    extern "C" {
        fn close(fd: i32) -> i32;
    }
    // SAFETY: close(2) takes one integer and checks it. Every caller keeps the rule above,
    // so no handle has the number.
    unsafe { close(fd) };
}

/// Whether the number is open, and if so whether for reading and writing.
pub fn access(fd: i32) -> io::Result<(bool, bool)> {
    // fcntl(2) and open(2). O_ACCMODE and its values are the same everywhere.
    let mode = flag_word(fd, FlagWord::GetStatus, 0)? & 3;
    Ok((mode != 1, mode != 0))
}

/// The status flags that fcntl(2) tells of an open file, by the names of the options of open(2).
/// Some systems have one bit for several of them. The numbers are those of the libc crate.
pub const STATUS_FLAGS: &[(&str, i32)] = {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    {
        const DIRECT: i32 = match cfg!(target_arch = "aarch64") {
            true => 0x1_0000,
            false => 0x4000,
        };
        &[
            ("append", 0x400),
            ("async", 0x2000),
            ("sync", 0x10_1000),
            ("nonblock", 0x800),
            ("fsync", 0x10_1000),
            ("dsync", 0x1000),
            ("rsync", 0x10_1000),
            ("direct", DIRECT),
            ("noatime", 0x4_0000),
        ]
    }
    #[cfg(target_os = "macos")]
    {
        &[
            ("append", 8),
            ("async", 0x40),
            ("sync", 0x80),
            ("nonblock", 4),
            ("fsync", 0x80),
            ("dsync", 0x40_0000),
        ]
    }
    #[cfg(target_os = "freebsd")]
    {
        &[
            ("append", 8),
            ("async", 0x40),
            ("sync", 0x80),
            ("nonblock", 4),
            ("fsync", 0x80),
            ("dsync", 0x100_0000),
            ("direct", 0x1_0000),
        ]
    }
};

/// The status flags of a number, which may be closed, and whether exec closes it.
pub fn flags(fd: i32) -> io::Result<(i32, bool)> {
    // FD_CLOEXEC is 1 everywhere.
    let closes = flag_word(fd, FlagWord::GetDescriptor, 0)? & 1 != 0;
    Ok((flag_word(fd, FlagWord::GetStatus, 0)?, closes))
}

/// Set the status flags of a number. The system leaves those alone that only open(2) sets.
pub fn set_flags(fd: i32, status: i32) -> io::Result<()> {
    flag_word(fd, FlagWord::SetStatus, status).map(|_| ())
}

/// Have reads wait for input again where the open file has them fail, as another program can
/// leave it. False means that this was not so, or cannot change.
pub fn wait_again(fd: i32) -> bool {
    let blocked = crate::OpenFlags::NONBLOCK as i32;
    flags(fd).is_ok_and(|(status, _)| {
        status & blocked != 0 && set_flags(fd, status & !blocked).is_ok()
    })
}

/// Return unread bytes to a seekable file. A pipe or terminal fails.
pub fn seek_back(fd: i32, count: usize) -> io::Result<()> {
    const SEEK_CUR: i32 = 1;
    // Std seeks only in a File it owns.
    if numbers::lseek(fd, -(count as i64), SEEK_CUR) < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn parent_id() -> u32 {
    std::os::unix::process::parent_id()
}

const RUSAGE_SELF: i32 = 0;
const RUSAGE_CHILDREN: i32 = -1;

// getrusage(2). A timeval is two 64-bit words, and macOS pads the second,
// which child_usage checks for the same record from wait4(2).
#[repr(C)]
#[derive(Default)]
struct Time {
    sec: i64,
    usec: [i32; 2],
}
#[repr(C)]
#[derive(Default)]
struct Record {
    times: [Time; 2],
    /// The highest memory, and other counters.
    rest: [i64; 14],
    /// What musl's header adds to the record.
    #[cfg(target_os = "linux")]
    reserved: [i64; 16],
}

fn usage(who: i32) -> io::Result<Record> {
    #[cfg(not(target_os = "breenix"))]
    extern "C" {
        fn getrusage(who: i32, usage: *mut Record) -> i32;
    }
    let mut record = Record::default();
    #[cfg(not(target_os = "breenix"))]
    // SAFETY: getrusage(2) writes one record to the exclusive local. Std
    // does not report CPU time.
    check(unsafe { getrusage(who, &mut record) })?;
    // Our C library defines getrusage(2) only for the hosted toolchain.
    #[cfg(target_os = "breenix")]
    {
        use libbreenix::{raw, syscall::nr};
        let usage: *mut Record = &mut record;
        // SAFETY: as above, with the arguments in the kernel's registers.
        let status = unsafe { raw::syscall2(nr::GETRUSAGE, who as u64, usage as u64) } as i64;
        if status < 0 {
            return Err(io::Error::from_raw_os_error(-status as i32));
        }
    }
    Ok(record)
}

/// The most memory that this process had so far, in bytes.
pub fn peak_memory() -> io::Result<u64> {
    let [highest, ..] = usage(RUSAGE_SELF)?.rest;
    // getrusage(2): macOS counts bytes, and the others KiB.
    let unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
    Ok((highest.max(0) as u64).saturating_mul(unit))
}

/// User and system seconds of this process, then of its reaped children.
pub fn times() -> io::Result<[f64; 4]> {
    let mut seconds = [0.0; 4];
    for (who, out) in [RUSAGE_SELF, RUSAGE_CHILDREN]
        .into_iter()
        .zip(seconds.chunks_mut(2))
    {
        for (out, Time { sec, usec }) in out.iter_mut().zip(usage(who)?.times) {
            // Microseconds are below one million, and the targets are little-endian, so the low half holds them.
            *out = sec as f64 + f64::from(usec[0]) / 1e6;
        }
    }
    Ok(seconds)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Cpu = limits::RLIMIT_CPU as isize,
    FileSize = limits::RLIMIT_FSIZE as isize,
    Data = limits::RLIMIT_DATA as isize,
    Stack = limits::RLIMIT_STACK as isize,
    Core = limits::RLIMIT_CORE as isize,
    Processes = limits::RLIMIT_NPROC as isize,
    Files = limits::RLIMIT_NOFILE as isize,
    AddressSpace = limits::RLIMIT_AS as isize,
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Resident = limits::RLIMIT_RSS as isize,
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    LockedMemory = limits::RLIMIT_MEMLOCK as isize,
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Locks = limits::RLIMIT_LOCKS as isize,
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Signals = limits::RLIMIT_SIGPENDING as isize,
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Queues = limits::RLIMIT_MSGQUEUE as isize,
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Nice = limits::RLIMIT_NICE as isize,
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Realtime = limits::RLIMIT_RTPRIO as isize,
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    RealtimeTime = limits::RLIMIT_RTTIME as isize,
}

/// The soft and hard limits, where an absent one is unlimited.
pub fn limit(which: Limit) -> io::Result<[Option<u64>; 2]> {
    extern "C" {
        fn getrlimit(which: i32, limits: *mut [u64; 2]) -> i32;
    }
    let mut values = [0; 2];
    // SAFETY: getrlimit(2) writes two 64-bit words to the exclusive array.
    check(unsafe { getrlimit(which as i32, &mut values) })?;
    Ok(values.map(|v| (v < limits::RLIM_INFINITY).then_some(v)))
}

/// How many directories a program keeps open to find the names in a tree from them: a quarter
/// of the files that it may have open (ulimit -n), from 1 to 64. The rest is for the files.
pub fn most_open() -> usize {
    let most = limit(Limit::Files).ok().and_then(|[soft, _]| soft);
    most.map_or(64, |most| (most / 4).clamp(1, 64) as usize)
}

pub fn set_limit(which: Limit, values: [Option<u64>; 2]) -> io::Result<()> {
    extern "C" {
        fn setrlimit(which: i32, limits: *const [u64; 2]) -> i32;
    }
    let values = values.map(|v| v.unwrap_or(limits::RLIM_INFINITY));
    // SAFETY: setrlimit(2) only reads two 64-bit words of the live array.
    check(unsafe { setrlimit(which as i32, &values) }).map(|_| ())
}

/// The home directory in a user's account entry.
pub fn home_directory(name: &[u8]) -> Option<Vec<u8>> {
    Some(crate::accounts::user(name)?.home)
}

/// End this process at once, as a copy of a shell does. Nothing that std or the C library
/// keeps for the end runs, so text that a buffer of theirs holds is lost.
pub fn leave(status: i32) -> ! {
    extern "C" {
        fn _exit(status: i32) -> !;
    }
    // SAFETY: _exit(2) takes an integer, and runs nothing of the caller's.
    unsafe { _exit(status) }
}
