//! This program, started once more under the name that it was started by.
use std::{ffi::OsStr, io, os::unix::process::CommandExt, path::PathBuf, process::Command};

/// The path that was executed, before links are followed. Nothing, when another file has that
/// path by now, or when there is no /proc to say whether it is a script.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn started_by() -> Option<PathBuf> {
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
    // SAFETY: getauxval only reads the process's auxiliary vector.
    let address = unsafe { getauxval(AT_EXECFN) } as *const std::ffi::c_char;
    if address.is_null() {
        return None;
    }
    // SAFETY: getauxval(3) says that a value of this kind points to the path that was
    // executed, a string that stays on the stack of the program.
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
fn started_by() -> Option<PathBuf> {
    use std::{ffi::CStr, os::unix::ffi::OsStringExt};
    extern "C" {
        fn elf_aux_info(kind: i32, buffer: *mut u8, size: i32) -> i32;
    }
    // elf_aux_info(3), from sys/elf_common.h.
    const AT_EXECPATH: i32 = 15;
    let mut buffer = [0u8; 1024];
    // SAFETY: elf_aux_info(3) writes at most the size passed to the private buffer, with a
    // terminator.
    if unsafe { elf_aux_info(AT_EXECPATH, buffer.as_mut_ptr(), buffer.len() as i32) } != 0 {
        return None;
    }
    let path = CStr::from_bytes_until_nul(&buffer).ok()?.to_bytes().to_vec();
    Some(PathBuf::from(std::ffi::OsString::from_vec(path)))
}

/// The path that was executed, before links are followed.
#[cfg(target_os = "macos")]
fn started_by() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// This program once more, called `name`, for a server that goes on in the background or that
/// does each piece of its work in a process of its own.
///
/// It is started by the path that started this process, before links are followed: a system
/// calls a process by the last part of that path. So a `syslogd` that was started through a link
/// called `site-log` goes on as `site-log`, which is what `start-stop-daemon --name` and pgrep(1)
/// look for. A file that was replaced while it ran is used as it was, so that both processes are of
/// one version.
pub fn again(name: impl AsRef<OsStr>) -> io::Result<Command> {
    let path = match started_by() {
        Some(path) => std::path::absolute(path)?,
        None => std::env::current_exe()?,
    };
    // The path of a file that was replaced ends in " (deleted)" here, and nothing has it.
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    let path = if path.exists() { path } else { "/proc/self/exe".into() };
    let mut command = Command::new(path);
    command.arg0(name);
    Ok(command)
}
