//! The name that a program was started by, whatever its first argument says.
use std::path::PathBuf;

/// The path that was executed, before links are followed. Breenix does not tell it, and
/// without /proc Linux does not say whether it is a script.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn started_by() -> Option<PathBuf> {
    use std::{
        ffi::CStr,
        os::unix::{ffi::OsStringExt, fs::MetadataExt},
        path::Path,
    };
    extern "C" {
        fn getauxval(kind: std::ffi::c_ulong) -> std::ffi::c_ulong;
    }
    // getauxval(3), from linux/auxvec.h.
    const AT_EXECFN: std::ffi::c_ulong = 31;
    // SAFETY: getauxval only reads the process's auxiliary vector. Std has no access to it.
    let address = unsafe { getauxval(AT_EXECFN) } as *const std::ffi::c_char;
    if address.is_null() {
        return None;
    }
    // SAFETY: getauxval(3) says that a value of this kind points to the path that was
    // executed, a string that stays on the stack of the program. Std has no access to it.
    let path = unsafe { CStr::from_ptr(address) }.to_bytes().to_vec();
    let path = PathBuf::from(std::ffi::OsString::from_vec(path));
    // For a script it is the script, and not the program that reads it.
    let file = |path: &Path| path.metadata().ok().map(|found| (found.dev(), found.ino()));
    let own = file(&path);
    (own.is_some() && own == file(Path::new("/proc/self/exe"))).then_some(path)
}

/// The path that was executed, before links are followed. For a symbolic link that a
/// relative path led to, it is the path of the file, so only a path that is a link itself
/// is sure to be the one that was executed.
#[cfg(target_os = "freebsd")]
pub fn started_by() -> Option<PathBuf> {
    use std::{ffi::CStr, os::unix::ffi::OsStringExt};
    extern "C" {
        fn elf_aux_info(kind: i32, buffer: *mut u8, size: i32) -> i32;
    }
    // elf_aux_info(3), from sys/elf_common.h.
    const AT_EXECPATH: i32 = 15;
    let mut buffer = [0u8; 1024];
    // SAFETY: elf_aux_info(3) writes at most the size passed to the private buffer, with a
    // terminator. Std has no access to the auxiliary vector.
    if unsafe { elf_aux_info(AT_EXECPATH, buffer.as_mut_ptr(), buffer.len() as i32) } != 0 {
        return None;
    }
    let path = CStr::from_bytes_until_nul(&buffer).ok()?.to_bytes().to_vec();
    Some(PathBuf::from(std::ffi::OsString::from_vec(path)))
}

/// The path that was executed, before links are followed.
#[cfg(target_os = "macos")]
pub fn started_by() -> Option<PathBuf> {
    std::env::current_exe().ok()
}
