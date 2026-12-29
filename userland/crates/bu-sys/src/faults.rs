//! System calls on files that fail on purpose, for tests on Linux. No program has them.
//!
//! The linker puts these functions between a program and the C library, with an option such as
//! `--wrap=openat` for each: a call of `openat` comes to `__wrap_openat` here, and
//! `__real_openat` is the library's own. So the calls of the standard library fail, too. The
//! environment says which one:
//!
//!     BU_FAULT=COUNT:KIND[:CALL[@NAME]]    BU_FAULT_ROOT=FOLDER    BU_FAULT_LOG=FILE
//!
//! Only calls on files and folders below FOLDER count, and only those of CALL, or whose path has
//! NAME in it, if these are there. KIND is `once` (that call fails with EIO), `stays` (so does
//! each later one of the same kind on the same file), `full` (from there on the disk is full, and
//! the write that meets it first takes one half), or `kill` (the process ends there). FILE gets a
//! line about the call. Without that line the run had fewer calls.
use std::{
    ffi::{c_char, c_int, c_long, c_uint, c_void, CStr},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        Mutex, OnceLock,
    },
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Once,
    Stays,
    Full,
    Kill,
}
struct Plan {
    at: u64,
    kind: Kind,
    call: String,
    name: String,
    root: String,
    log: String,
}
const EIO: i32 = 5;
const ENOSPC: i32 = 28;
static COUNT: AtomicU64 = AtomicU64::new(0);
static FULL: AtomicBool = AtomicBool::new(false);
/// The kind and the file of a call that goes on failing.
static BAD: Mutex<Option<(&str, String)>> = Mutex::new(None);

fn plan() -> Option<&'static Plan> {
    static PLAN: OnceLock<Option<Plan>> = OnceLock::new();
    let read = || {
        let text = std::env::var("BU_FAULT").ok()?;
        let mut parts = text.splitn(3, ':');
        let at = parts.next()?.parse().ok()?;
        let kind = match parts.next()? {
            "stays" => Kind::Stays,
            "full" => Kind::Full,
            "kill" => Kind::Kill,
            _ => Kind::Once,
        };
        let which = parts.next().unwrap_or_default();
        let (call, name) = which.split_once('@').unwrap_or((which, ""));
        let of = |name| std::env::var(name).unwrap_or_default();
        let (call, name) = (call.to_owned(), name.to_owned());
        Some(Plan { at, kind, call, name, root: of("BU_FAULT_ROOT"), log: of("BU_FAULT_LOG") })
    };
    PLAN.get_or_init(read).as_ref()
}

/// Where a call goes: to a descriptor, or to a path from a folder.
#[derive(Clone, Copy)]
enum At {
    Fd(c_int),
    Path(c_int, *const c_char),
}
const HERE: c_int = -100;

/// The path that a descriptor was opened with, or nothing for a pipe and the like.
fn path_of(fd: c_int) -> String {
    let link = format!("/proc/self/fd/{fd}\0");
    // Not on the stack: a process that posix_spawn(3) begins has 5 KB of it as it closes its pipe.
    let mut out = vec![0_u8; 4096];
    // SAFETY: the name ends in a NUL, and the call writes at most the size of the array.
    let n = unsafe { __real_readlinkat(HERE, link.as_ptr().cast(), out.as_mut_ptr().cast(), out.len()) };
    let n = usize::try_from(n).unwrap_or(0);
    String::from_utf8_lossy(&out[..n]).into_owned()
}
fn whole(at: At) -> String {
    match at {
        At::Fd(fd) => path_of(fd),
        At::Path(dir, path) => {
            // SAFETY: a caller gives a path to these calls that ends in a NUL.
            let path = unsafe { CStr::from_ptr(path) }.to_string_lossy();
            // Attributes of a file that is open go by such a name.
            if let Some((fd, rest)) = path.strip_prefix("/proc/self/fd/").map(|path| path.split_once('/').unwrap_or((path, ""))) {
                let folder = fd.parse().map(path_of).unwrap_or_default();
                return if rest.is_empty() { folder } else { format!("{folder}/{rest}") };
            }
            if path.starts_with('/') {
                return path.into_owned();
            }
            let dir = if dir == HERE {
                std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default()
            } else {
                path_of(dir)
            };
            format!("{dir}/{path}")
        }
    }
}
/// The error that this call fails with, if it does. SPACE: it needs room on the disk.
fn failed(call: &'static str, space: bool, at: At) -> Option<i32> {
    let plan = plan()?;
    if matches!(at, At::Fd(0..=2)) || plan.kind == Kind::Full && !space {
        return None;
    }
    if let At::Path(_, path) = at {
        // The C library makes futimens and fstat of these, and they were counted.
        // SAFETY: a path that is not null ends in a NUL.
        if path.is_null() || call == "stat" && unsafe { *path == 0 } {
            return None;
        }
    }
    let path = whole(at);
    if !path.starts_with(&plan.root) || !plan.call.is_empty() && plan.call != call || !path.contains(&plan.name) {
        return None;
    }
    if FULL.load(SeqCst) {
        return Some(ENOSPC);
    }
    let mut bad = BAD.lock().ok()?;
    if bad.as_ref().is_some_and(|bad| bad.0 == call && bad.1 == path) {
        return Some(EIO);
    }
    if COUNT.fetch_add(1, SeqCst) + 1 != plan.at {
        return None;
    }
    let line = format!("{call} {path}\n");
    let log = format!("{}\0", plan.log);
    // SAFETY: the name ends in a NUL, the line is as long as is said, and the descriptor is this
    // function's own. O_WRONLY, O_CREAT, and O_APPEND have these numbers on both processors.
    unsafe {
        let fd = __real_open(log.as_ptr().cast(), 0o2101, 0o644);
        __real_write(fd, line.as_ptr().cast(), line.len());
        __real_close(fd);
    }
    match plan.kind {
        Kind::Once => {}
        Kind::Stays => *bad = Some((call, path)),
        Kind::Full => {
            FULL.store(true, SeqCst);
            return Some(ENOSPC);
        }
        Kind::Kill => {
            crate::numbers::kill(std::process::id().cast_signed(), 9);
        }
    }
    Some(EIO)
}
fn set(error: i32) {
    // SAFETY: the C library gives the address of this thread's error number.
    unsafe { *__errno_location() = error }
}

extern "C" {
    fn __errno_location() -> *mut c_int;
    fn __real_write(fd: c_int, data: *const c_void, n: usize) -> isize;
    fn __real_close(fd: c_int) -> c_int;
    fn __real_readdir(stream: *mut c_void) -> *mut c_void;
    fn dirfd(stream: *mut c_void) -> c_int;
    fn __real_syscall(number: c_long, a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> c_long;
}

/// A call that gives -1 when it fails, and where it goes. `room`: it needs space.
macro_rules! wrapped {
    ($($room:literal $wrap:ident $real:ident $name:literal ($($arg:ident: $type:ty),*) -> $out:ty, $at:expr;)*) => {
        extern "C" { $(fn $real($($arg: $type),*) -> $out;)* }
        $(
            /// # Safety
            ///
            /// As for the function of the C library that it stands before.
            #[no_mangle]
            unsafe extern "C" fn $wrap($($arg: $type),*) -> $out {
                if let Some(error) = failed($name, $room, $at) {
                    set(error);
                    return -1;
                }
                // SAFETY: the caller keeps the rules of the library's function.
                unsafe { $real($($arg),*) }
            }
        )*
    };
}
type Name = *const c_char;
type Data = *mut c_void;
wrapped! {
    false __wrap_openat __real_openat "openat" (dir: c_int, path: Name, flags: c_int, mode: c_uint) -> c_int, At::Path(dir, path);
    false __wrap_open __real_open "open" (path: Name, flags: c_int, mode: c_uint) -> c_int, At::Path(HERE, path);
    false __wrap_read __real_read "read" (fd: c_int, data: Data, n: usize) -> isize, At::Fd(fd);
    false __wrap_pread __real_pread "read" (fd: c_int, data: Data, n: usize, at: i64) -> isize, At::Fd(fd);
    false __wrap_readv __real_readv "read" (fd: c_int, data: Data, n: c_int) -> isize, At::Fd(fd);
    true __wrap_writev __real_writev "write" (fd: c_int, data: Data, n: c_int) -> isize, At::Fd(fd);
    false __wrap_fsync __real_fsync "fsync" (fd: c_int) -> c_int, At::Fd(fd);
    false __wrap_ftruncate __real_ftruncate "ftruncate" (fd: c_int, size: i64) -> c_int, At::Fd(fd);
    true __wrap_fallocate __real_fallocate "fallocate" (fd: c_int, mode: c_int, at: i64, n: i64) -> c_int, At::Fd(fd);
    false __wrap_fstat __real_fstat "fstat" (fd: c_int, out: Data) -> c_int, At::Fd(fd);
    false __wrap_stat __real_stat "stat" (path: Name, out: Data) -> c_int, At::Path(HERE, path);
    false __wrap_lstat __real_lstat "stat" (path: Name, out: Data) -> c_int, At::Path(HERE, path);
    false __wrap_fstatat __real_fstatat "stat" (dir: c_int, path: Name, out: Data, flags: c_int) -> c_int, At::Path(dir, path);
    false __wrap_renameat __real_renameat "rename" (from: c_int, old: Name, to: c_int, new: Name) -> c_int, At::Path(to, new);
    false __wrap_rename __real_rename "rename" (old: Name, new: Name) -> c_int, At::Path(HERE, new);
    false __wrap_linkat __real_linkat "link" (from: c_int, old: Name, to: c_int, new: Name, flags: c_int) -> c_int, At::Path(to, new);
    false __wrap_unlinkat __real_unlinkat "unlink" (dir: c_int, path: Name, flags: c_int) -> c_int, At::Path(dir, path);
    false __wrap_unlink __real_unlink "unlink" (path: Name) -> c_int, At::Path(HERE, path);
    false __wrap_rmdir __real_rmdir "unlink" (path: Name) -> c_int, At::Path(HERE, path);
    true __wrap_mkdirat __real_mkdirat "mkdir" (dir: c_int, path: Name, mode: c_uint) -> c_int, At::Path(dir, path);
    true __wrap_mkdir __real_mkdir "mkdir" (path: Name, mode: c_uint) -> c_int, At::Path(HERE, path);
    true __wrap_mknodat __real_mknodat "mknod" (dir: c_int, path: Name, mode: c_uint, device: u64) -> c_int, At::Path(dir, path);
    true __wrap_symlinkat __real_symlinkat "symlink" (target: Name, dir: c_int, path: Name) -> c_int, At::Path(dir, path);
    false __wrap_readlinkat __real_readlinkat "readlink" (dir: c_int, path: Name, out: *mut c_char, n: usize) -> isize, At::Path(dir, path);
    false __wrap_readlink __real_readlink "readlink" (path: Name, out: *mut c_char, n: usize) -> isize, At::Path(HERE, path);
    false __wrap_chmod __real_chmod "chmod" (path: Name, mode: c_uint) -> c_int, At::Path(HERE, path);
    false __wrap_fchmod __real_fchmod "chmod" (fd: c_int, mode: c_uint) -> c_int, At::Fd(fd);
    false __wrap_fchown __real_fchown "chown" (fd: c_int, uid: c_uint, gid: c_uint) -> c_int, At::Fd(fd);
    false __wrap_fchownat __real_fchownat "chown" (dir: c_int, path: Name, uid: c_uint, gid: c_uint, flags: c_int) -> c_int, At::Path(dir, path);
    false __wrap_futimens __real_futimens "utimes" (fd: c_int, times: Data) -> c_int, At::Fd(fd);
    false __wrap_utimensat __real_utimensat "utimes" (dir: c_int, path: Name, times: Data, flags: c_int) -> c_int, At::Path(dir, path);
    false __wrap_getxattr __real_getxattr "getxattr" (path: Name, name: Name, out: Data, n: usize) -> isize, At::Path(HERE, path);
    false __wrap_lgetxattr __real_lgetxattr "getxattr" (path: Name, name: Name, out: Data, n: usize) -> isize, At::Path(HERE, path);
    false __wrap_listxattr __real_listxattr "listxattr" (path: Name, out: Data, n: usize) -> isize, At::Path(HERE, path);
    false __wrap_llistxattr __real_llistxattr "listxattr" (path: Name, out: Data, n: usize) -> isize, At::Path(HERE, path);
    true __wrap_setxattr __real_setxattr "setxattr" (path: Name, name: Name, data: Data, n: usize, flags: c_int) -> c_int, At::Path(HERE, path);
    true __wrap_lsetxattr __real_lsetxattr "setxattr" (path: Name, name: Name, data: Data, n: usize, flags: c_int) -> c_int, At::Path(HERE, path);
    false __wrap_removexattr __real_removexattr "removexattr" (path: Name, name: Name) -> c_int, At::Path(HERE, path);
    false __wrap_lremovexattr __real_lremovexattr "removexattr" (path: Name, name: Name) -> c_int, At::Path(HERE, path);
    true __wrap_sendfile __real_sendfile "write" (to: c_int, from: c_int, at: Data, n: usize) -> isize, At::Fd(to);
}

/// # Safety
///
/// As for write(2).
#[no_mangle]
unsafe extern "C" fn __wrap_write(fd: c_int, data: *const c_void, n: usize) -> isize {
    let was_full = FULL.load(SeqCst);
    let Some(error) = failed("write", true, At::Fd(fd)) else {
        // SAFETY: the caller keeps the rules of write(2).
        return unsafe { __real_write(fd, data, n) };
    };
    if error == ENOSPC && !was_full && n > 1 {
        // SAFETY: as above, with less of the same data.
        return unsafe { __real_write(fd, data, n / 2) };
    }
    set(error);
    -1
}

/// The descriptor is gone afterward, too, as on Linux.
/// # Safety
///
/// As for close(2).
#[no_mangle]
unsafe extern "C" fn __wrap_close(fd: c_int) -> c_int {
    let error = failed("close", false, At::Fd(fd));
    // SAFETY: the caller keeps the rules of close(2).
    let result = unsafe { __real_close(fd) };
    let Some(error) = error else { return result };
    set(error);
    -1
}

/// # Safety
///
/// As for readdir(3).
#[no_mangle]
unsafe extern "C" fn __wrap_readdir(stream: *mut c_void) -> *mut c_void {
    // SAFETY: the caller gives an open stream.
    let fd = unsafe { dirfd(stream) };
    if let Some(error) = failed("readdir", false, At::Fd(fd)) {
        set(error);
        return std::ptr::null_mut();
    }
    // SAFETY: as above.
    unsafe { __real_readdir(stream) }
}

/// # Safety
///
/// As for syscall(2).
#[no_mangle]
unsafe extern "C" fn __wrap_syscall(number: c_long, a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> c_long {
    let numbers = if cfg!(target_arch = "aarch64") { [291, 276, 54, 53] } else { [332, 316, 260, 268] };
    let names = ["statx", "rename", "chown", "chmod"];
    // All of them have a folder and a path first, and renameat2 has the new ones behind these.
    for (n, name) in std::iter::zip(numbers, names) {
        let (dir, path) = if name == "rename" { (c, d) } else { (a, b) };
        if number == n {
            if let Some(error) = failed(name, false, At::Path(dir as c_int, path as Name)) {
                set(error);
                return -1;
            }
        }
    }
    // copy_file_range(2)
    if number == if cfg!(target_arch = "aarch64") { 285 } else { 326 } {
        if let Some(error) = failed("write", true, At::Fd(c as c_int)) {
            set(error);
            return -1;
        }
    }
    // SAFETY: the caller keeps the rules of the system call.
    unsafe { __real_syscall(number, a, b, c, d, e, f) }
}
