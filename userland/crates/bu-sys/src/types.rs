//! Values used by commands. Only the backend handles C layouts and padding.
use crate::os;

/// A time or a length of time (POSIX `<time.h>`). The nanoseconds are below 1,000,000,000
/// and count forward, also before 1970.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub struct Timespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

/// What a system tells of a file: stat(3type), and POSIX `<sys/stat.h>`. Each field is as
/// wide as in the widest record of the four systems.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub struct Status {
    pub st_dev: u64,
    pub st_ino: u64,
    /// File type and permissions.
    pub st_mode: u32,
    pub st_nlink: u64,
    pub st_uid: u32,
    pub st_gid: u32,
    /// The device that a special file stands for.
    pub st_rdev: u64,
    pub st_size: i64,
    pub st_blksize: i64,
    /// The space that the file takes, in units of 512 bytes.
    pub st_blocks: i64,
    pub st_atime: i64,
    pub st_atime_nsec: i64,
    pub st_mtime: i64,
    pub st_mtime_nsec: i64,
    pub st_ctime: i64,
    pub st_ctime_nsec: i64,
}

/// What a system tells of a file system: statfs(2), with the names of Linux.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub struct FsStatus {
    pub f_type: i64,
    pub f_bsize: i64,
    /// The unit of the three counts of blocks.
    pub f_frsize: i64,
    pub f_blocks: u64,
    pub f_bfree: u64,
    /// The free blocks that a user without privileges can have.
    pub f_bavail: u64,
    pub f_files: u64,
    pub f_ffree: u64,
    pub f_fsid: [i32; 2],
    pub f_namelen: i64,
    pub f_flags: i64,
    /// The name of the type, up to the first NUL.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    pub f_fstypename: [u8; 16],
}

impl Timespec {
    pub fn as_nanos(&self) -> i128 {
        i128::from(self.tv_sec) * 1_000_000_000 + i128::from(self.tv_nsec)
    }
}

/// One address of a network interface.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct NetworkInterface {
    pub name: std::ffi::OsString,
    pub up: bool,
    pub loopback: bool,
    pub address: std::net::IpAddr,
    /// All bits, for an address without a mask of its own family.
    pub mask: std::net::IpAddr,
}

/// The interface, the address, and the length of the prefix in a line of
/// /proc/net/if_inet6 (proc(5)).
#[cfg(any(test, target_os = "breenix"))]
pub(crate) fn v6_row(line: &str) -> Option<(&str, std::net::Ipv6Addr, u32)> {
    let mut words = line.split_ascii_whitespace();
    let address = u128::from_str_radix(words.next()?, 16).ok()?;
    let prefix = words.nth(1).and_then(|n| u32::from_str_radix(n, 16).ok())?;
    let name = words.nth(2)?;
    (prefix <= 128).then_some((name, address.into(), prefix))
}
#[cfg(any(test, target_os = "breenix"))]
pub(crate) fn v6_mask(prefix: u32) -> u128 {
    u128::MAX.checked_shl(128 - prefix).unwrap_or(0)
}
#[test]
fn rows_of_the_ipv6_table() {
    let row = "20010db8000000000000000000000007 02 40 00 80     eth0";
    let (name, address, prefix) = v6_row(row).unwrap();
    assert_eq!((name, prefix), ("eth0", 64));
    assert_eq!(address.to_string(), "2001:db8::7");
    let masks = [0, 64, 128].map(v6_mask);
    assert_eq!(masks, [0, u128::MAX << 64, u128::MAX]);
    let long = row.replace(" 40 ", " 81 ");
    for bad in ["", "0 0", &row[..40], &row[..45], &long, "g 02 40 00 80 eth0"] {
        assert_eq!(v6_row(bad), None, "{bad}");
    }
}

/// A signal disposition: the default, `SIG_IGN`, or a handler. Safe code
/// cannot make one from a number, so it cannot install a stray address.
///
/// A handler interrupts arbitrary code, and safe Rust cannot check that it
/// makes only async-signal-safe calls. So handlers belong to this crate, and
/// safe code cannot install one of its own:
///
/// ```compile_fail,E0599
/// extern "C" fn allocate(_: i32) {
///     drop(vec![0; 64]);
/// }
/// bu_sys::signal::Sigaction::new(allocate);
/// ```
///
/// It remembers whether the code takes three arguments, so `Sigaction::flags`
/// does not hold `SA_SIGINFO`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Handler {
    address: u64,
    siginfo: bool,
}
impl Handler {
    /// `SIG_DFL` or `SIG_IGN`.
    pub(crate) const fn named(address: u64) -> Self {
        Self {
            address,
            siginfo: false,
        }
    }
    pub(crate) fn call(handler: extern "C" fn(i32)) -> Self {
        Self::named(handler as *const () as u64)
    }
    /// A handler that also gets the signal's siginfo_t and context.
    pub(crate) fn call_with_info(handler: extern "C" fn(i32, *const i32, *const ())) -> Self {
        Self {
            siginfo: true,
            ..Self::named(handler as *const () as u64)
        }
    }
    /// Split an action read from the system into its handler and other flags.
    pub(crate) fn from_system(address: u64, flags: u64) -> (Self, u64) {
        let code = ![os::SIG_DFL, os::SIG_IGN].contains(&address);
        let siginfo = code && flags & os::SA_SIGINFO != 0;
        (Self { address, siginfo }, flags & !os::SA_SIGINFO)
    }
    /// Whether this is a function, and neither `SIG_DFL` nor `SIG_IGN`.
    #[cfg(target_os = "linux")]
    pub(crate) fn is_code(self) -> bool {
        ![os::SIG_DFL, os::SIG_IGN].contains(&self.address)
    }
    /// The address and the complete flags to install.
    pub(crate) fn to_system(self, flags: u64) -> std::io::Result<(u64, u64)> {
        if flags & os::SA_SIGINFO != 0 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let siginfo = if self.siginfo { os::SA_SIGINFO } else { 0 };
        Ok((self.address, flags | siginfo))
    }
}

/// Child CPU time in seconds and microseconds, peak RSS in KiB, and the
/// other counters, in getrusage(2) order.
#[derive(Default)]
#[repr(C)]
pub struct Usage<T = [i64; 2]> {
    pub user: T,
    pub system: T,
    pub maxrss: i64,
    pub ixrss: i64,
    pub idrss: i64,
    pub isrss: i64,
    pub minflt: i64,
    pub majflt: i64,
    pub nswap: i64,
    pub inblock: i64,
    pub oublock: i64,
    pub msgsnd: i64,
    pub msgrcv: i64,
    pub nsignals: i64,
    pub nvcsw: i64,
    pub nivcsw: i64,
}

impl From<&std::fs::Metadata> for Status {
    fn from(m: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            st_dev: m.dev(),
            st_ino: m.ino(),
            st_mode: m.mode(),
            st_nlink: m.nlink(),
            st_uid: m.uid(),
            st_gid: m.gid(),
            st_rdev: m.rdev(),
            st_size: m.size() as i64,
            st_blksize: m.blksize() as i64,
            st_blocks: m.blocks() as i64,
            st_atime: m.atime(),
            st_atime_nsec: m.atime_nsec(),
            st_mtime: m.mtime(),
            st_mtime_nsec: m.mtime_nsec(),
            st_ctime: m.ctime(),
            st_ctime_nsec: m.ctime_nsec(),
        }
    }
}
impl Status {
    pub fn is_file(&self) -> bool {
        self.st_mode & os::fs::S_IFMT == os::fs::S_IFREG
    }
    pub fn is_dir(&self) -> bool {
        self.st_mode & os::fs::S_IFMT == os::fs::S_IFDIR
    }
    pub fn is_symlink(&self) -> bool {
        self.st_mode & os::fs::S_IFMT == os::fs::S_IFLNK
    }
}

pub struct OpenFlags;
impl OpenFlags {
    #[cfg(target_os = "linux")]
    pub const NOATIME: u32 = os::abi::O_NOATIME;
    #[cfg(target_os = "breenix")]
    pub const NOATIME: u32 = libbreenix::fs::O_NOATIME;
    /// Transfer between the device and the program without the page cache.
    #[cfg(not(target_os = "macos"))]
    pub const DIRECT: u32 = crate::loopdev::OPEN_DIRECT as u32;
    pub const DIRECTORY: u32 = os::fs::O_DIRECTORY;
    pub const NOFOLLOW: u32 = os::fs::O_NOFOLLOW;
    pub const NONBLOCK: u32 = os::fs::O_NONBLOCK;
    /// Without O_CREAT, open(2) gives O_EXCL a meaning only for block
    /// devices: refuse the open while the device is in use (mounted).
    pub const EXCL: u32 = os::fs::O_EXCL;
}

/// Hold the file that `path` leads to, without opening the file itself: open(2) with O_PATH.
/// This needs no permission on the file, and no driver sees an open. Never ask
/// `OpenOptionsExt::custom_flags` for O_PATH: std leaves the bits of the access mode out of
/// those flags, and musl counts this one among them, because its O_SEARCH is the same bit.
/// A static program then opens the file for reading.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn pin(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let (parent, name) = (None, path);
    crate::Entry { parent, name }.pin(true, false)
}

pub struct Access;
impl Access {
    pub const READ: u32 = os::fs::R_OK;
    pub const WRITE: u32 = os::fs::W_OK;
    pub const EXECUTE: u32 = os::fs::X_OK;
}

pub const S_IFMT: u32 = os::fs::S_IFMT;
pub const S_IFDIR: u32 = os::fs::S_IFDIR;
pub const S_IFREG: u32 = os::fs::S_IFREG;
pub const S_IFLNK: u32 = os::fs::S_IFLNK;
pub const S_IFSOCK: u32 = os::fs::S_IFSOCK;
pub const S_IFBLK: u32 = os::fs::S_IFBLK;
pub const S_IFCHR: u32 = os::fs::S_IFCHR;
pub const S_IFIFO: u32 = os::fs::S_IFIFO;
