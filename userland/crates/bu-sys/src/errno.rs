//! Host errno values for cases where std::io::ErrorKind loses information.
use std::io;

#[cfg(target_os = "linux")]
pub use crate::os::abi::EIDRM;
#[cfg(target_os = "macos")]
pub use crate::os::abi::ENOTSUP;
#[cfg(not(target_os = "breenix"))]
pub use crate::os::abi::{EBADF, EIO, ELOOP, EMFILE, ENODEV, ENOTTY, ENXIO, EPERM, ESRCH};

/// The system takes the file for no program. The number is the same everywhere.
pub const ENOEXEC: i32 = 8;
/// A folder where a file is needed, and the same number everywhere too.
pub const EISDIR: i32 = 21;

#[cfg(target_os = "breenix")]
pub use guest::*;
#[cfg(target_os = "breenix")]
mod guest {
    use libbreenix::Errno;
    pub const EBADF: i32 = Errno::EBADF as i32;
    pub const EIO: i32 = Errno::EIO as i32;
    pub const EIDRM: i32 = 43;
    // Breenix file_error and realpath use the kernel number. The
    // libbreenix enum has no ELOOP and maps unknown values to EINVAL.
    pub const ELOOP: i32 = 40;
    pub const EMFILE: i32 = Errno::EMFILE as i32;
    pub const ENODEV: i32 = Errno::ENODEV as i32;
    pub const ENOTTY: i32 = Errno::ENOTTY as i32;
    pub const ENXIO: i32 = Errno::ENXIO as i32;
    pub const EPERM: i32 = Errno::EPERM as i32;
    pub const ESRCH: i32 = Errno::ESRCH as i32;
}

/// strerror(3) for a Linux or Breenix error number, as the reference's C
/// library words it (errno(3) lists most; Perl's `$!` printed them all).
pub fn words(number: i32) -> Option<&'static str> {
    Some(match number {
        1 => "Operation not permitted",
        2 => "No such file or directory",
        3 => "No such process",
        4 => "Interrupted system call",
        5 => "Input/output error",
        6 => "No such device or address",
        7 => "Argument list too long",
        8 => "Exec format error",
        9 => "Bad file descriptor",
        10 => "No child processes",
        11 => "Resource temporarily unavailable",
        12 => "Cannot allocate memory",
        13 => "Permission denied",
        14 => "Bad address",
        15 => "Block device required",
        16 => "Device or resource busy",
        17 => "File exists",
        18 => "Invalid cross-device link",
        19 => "No such device",
        20 => "Not a directory",
        21 => "Is a directory",
        22 => "Invalid argument",
        23 => "Too many open files in system",
        24 => "Too many open files",
        25 => "Inappropriate ioctl for device",
        26 => "Text file busy",
        27 => "File too large",
        28 => "No space left on device",
        29 => "Illegal seek",
        30 => "Read-only file system",
        31 => "Too many links",
        32 => "Broken pipe",
        33 => "Numerical argument out of domain",
        34 => "Numerical result out of range",
        35 => "Resource deadlock avoided",
        36 => "File name too long",
        37 => "No locks available",
        38 => "Function not implemented",
        39 => "Directory not empty",
        40 => "Too many levels of symbolic links",
        42 => "No message of desired type",
        43 => "Identifier removed",
        44 => "Channel number out of range",
        45 => "Level 2 not synchronized",
        46 => "Level 3 halted",
        47 => "Level 3 reset",
        48 => "Link number out of range",
        49 => "Protocol driver not attached",
        50 => "No CSI structure available",
        51 => "Level 2 halted",
        52 => "Invalid exchange",
        53 => "Invalid request descriptor",
        54 => "Exchange full",
        55 => "No anode",
        56 => "Invalid request code",
        57 => "Invalid slot",
        59 => "Bad font file format",
        60 => "Device not a stream",
        61 => "No data available",
        62 => "Timer expired",
        63 => "Out of streams resources",
        64 => "Machine is not on the network",
        65 => "Package not installed",
        66 => "Object is remote",
        67 => "Link has been severed",
        68 => "Advertise error",
        69 => "Srmount error",
        70 => "Communication error on send",
        71 => "Protocol error",
        72 => "Multihop attempted",
        73 => "RFS specific error",
        74 => "Bad message",
        75 => "Value too large for defined data type",
        76 => "Name not unique on network",
        77 => "File descriptor in bad state",
        78 => "Remote address changed",
        79 => "Can not access a needed shared library",
        80 => "Accessing a corrupted shared library",
        81 => ".lib section in a.out corrupted",
        82 => "Attempting to link in too many shared libraries",
        83 => "Cannot exec a shared library directly",
        84 => "Invalid or incomplete multibyte or wide character",
        85 => "Interrupted system call should be restarted",
        86 => "Streams pipe error",
        87 => "Too many users",
        88 => "Socket operation on non-socket",
        89 => "Destination address required",
        90 => "Message too long",
        91 => "Protocol wrong type for socket",
        92 => "Protocol not available",
        93 => "Protocol not supported",
        94 => "Socket type not supported",
        95 => "Operation not supported",
        96 => "Protocol family not supported",
        97 => "Address family not supported by protocol",
        98 => "Address already in use",
        99 => "Cannot assign requested address",
        100 => "Network is down",
        101 => "Network is unreachable",
        102 => "Network dropped connection on reset",
        103 => "Software caused connection abort",
        104 => "Connection reset by peer",
        105 => "No buffer space available",
        106 => "Transport endpoint is already connected",
        107 => "Transport endpoint is not connected",
        108 => "Cannot send after transport endpoint shutdown",
        109 => "Too many references: cannot splice",
        110 => "Connection timed out",
        111 => "Connection refused",
        112 => "Host is down",
        113 => "No route to host",
        114 => "Operation already in progress",
        115 => "Operation now in progress",
        116 => "Stale file handle",
        117 => "Structure needs cleaning",
        118 => "Not a XENIX named type file",
        119 => "No XENIX semaphores available",
        120 => "Is a named type file",
        121 => "Remote I/O error",
        122 => "Disk quota exceeded",
        123 => "No medium found",
        124 => "Wrong medium type",
        125 => "Operation canceled",
        126 => "Required key not available",
        127 => "Key has expired",
        128 => "Key has been revoked",
        129 => "Key was rejected by service",
        130 => "Owner died",
        131 => "State not recoverable",
        132 => "Operation not possible due to RF-kill",
        133 => "Memory page has hardware error",
        _ => return None,
    })
}

/// Why an operation failed, as commands say it: the reference's words, without
/// the "(os error N)" that std adds. An error that carries its own message
/// keeps it. Every diagnostic that shows an `io::Error` goes through here.
pub fn reason(error: &io::Error) -> String {
    use io::ErrorKind::*;
    if error.get_ref().is_some() {
        return error.to_string();
    }
    let number = error.raw_os_error();
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    if let Some(text) = number.and_then(words) {
        return text.into();
    }
    // Other systems number and word their errors differently.
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    match number {
        Some(ENXIO) => return "No such device or address".into(),
        Some(ENODEV) => return "No such device".into(),
        Some(ELOOP) => return "Too many levels of symbolic links".into(),
        // ERANGE, on macOS and FreeBSD.
        Some(34) => return "Numerical result out of range".into(),
        _ => (),
    }
    match error.kind() {
        NotFound => "No such file or directory",
        PermissionDenied if number != Some(EPERM) => "Permission denied",
        OutOfMemory => "Cannot allocate memory",
        ResourceBusy => "Device or resource busy",
        AlreadyExists => "File exists",
        CrossesDevices => "Invalid cross-device link",
        NotADirectory => "Not a directory",
        NotSeekable => "Illegal seek",
        IsADirectory => "Is a directory",
        InvalidInput => "Invalid argument",
        FileTooLarge => "File too large",
        StorageFull => "No space left on device",
        ReadOnlyFilesystem => "Read-only file system",
        TooManyLinks => "Too many links",
        InvalidFilename => "File name too long",
        DirectoryNotEmpty => "Directory not empty",
        Unsupported if number != Some(NO_CALL) => "Operation not supported",
        ConnectionRefused => "Connection refused",
        ConnectionReset => "Connection reset by peer",
        TimedOut => "Connection timed out",
        HostUnreachable => "No route to host",
        NetworkUnreachable => "Network is unreachable",
        AddrInUse => "Address already in use",
        AddrNotAvailable => "Cannot assign requested address",
        _ => {
            let text = error.to_string();
            let end = number.and_then(|n| text.strip_suffix(&format!(" (os error {n})")));
            return end.unwrap_or(&text).into();
        }
    }
    .into()
}
/// ENOSYS (the rust-lang libc crate's bindings).
const NO_CALL: i32 = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    38
} else {
    78
};

/// Clear errno before a call that reports failure only through it.
pub(crate) fn clear() {
    extern "C" {
        #[cfg_attr(
            any(target_os = "breenix", target_os = "linux"),
            link_name = "__errno_location"
        )]
        #[cfg_attr(any(target_os = "macos", target_os = "freebsd"), link_name = "__error")]
        fn slot() -> *mut i32;
    }
    // SAFETY: the C library returns the calling thread's own aligned errno, which lives as
    // long as the thread and which no reference covers.
    unsafe { *slot() = 0 }
}

pub fn directory_not_empty(error: &io::Error) -> bool {
    #[cfg(target_os = "breenix")]
    if error.raw_os_error() == Some(libbreenix::Errno::ENOTEMPTY as i32) {
        return true;
    }
    error.kind() == io::ErrorKind::DirectoryNotEmpty
}

pub fn argument_list_too_long(error: &io::Error) -> bool {
    #[cfg(target_os = "breenix")]
    {
        error.raw_os_error() == Some(libbreenix::Errno::E2BIG as i32)
    }
    #[cfg(not(target_os = "breenix"))]
    {
        error.kind() == io::ErrorKind::ArgumentListTooLong
    }
}
