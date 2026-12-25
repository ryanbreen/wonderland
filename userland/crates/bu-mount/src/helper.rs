//! The programs mount.TYPE and umount.TYPE in /sbin, which take over for filesystems that
//! need more than a system call (mount(8), EXTERNAL HELPERS).
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
    process::Command,
};

pub struct Helper {
    pub path: PathBuf,
    /// Whether it is for the part of the type before the last dot, and so has to be told
    /// the whole type.
    pub subtype: bool,
}

/// What the reference takes out of the environment, besides every name that starts with
/// LD_. These could make a shell or a program do something else for root.
const UNSAFE: [&str; 11] = [
    "BASH_ENV",
    "ENV",
    "HOME",
    "IFS",
    "KRB_CONF",
    "LIBPATH",
    "MAIL",
    "NLSPATH",
    "PATH",
    "SHELL",
    "SHLIB_PATH",
];

/// The helper of `command`, mount or umount, for a filesystem type.
pub fn find(command: &str, kind: &OsStr) -> Option<Helper> {
    let bytes = kind.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'/') {
        return None;
    }
    let named = |kind: &[u8]| {
        let name = [command.as_bytes(), b".", kind].concat();
        let path = Path::new("/sbin").join(OsStr::from_bytes(&name));
        path.exists().then_some(path)
    };
    if let Some(path) = named(bytes) {
        return Some(Helper {
            path,
            subtype: false,
        });
    }
    let dot = bytes.iter().rposition(|&b| b == b'.')?;
    let path = named(&bytes[..dot])?;
    Some(Helper {
        path,
        subtype: true,
    })
}

/// The path that a helper gets for the namespace that --namespace names.
pub fn namespace(name: &OsStr) -> OsString {
    let digits = !name.is_empty() && name.as_bytes().iter().all(u8::is_ascii_digit);
    if !digits {
        return name.to_owned();
    }
    format!("/proc/{}/ns/mnt", name.to_string_lossy()).into()
}

impl Helper {
    /// Run it, in the mount namespace `home` if there is one, and give its status: 255 if a
    /// signal ended it.
    pub fn run(&self, args: &[OsString], home: Option<&File>) -> io::Result<u8> {
        let mut command = Command::new(&self.path);
        command.args(args);
        for (name, _) in std::env::vars_os() {
            let linker = name.as_bytes().starts_with(b"LD_");
            if linker || UNSAFE.iter().any(|other| name == *other) {
                command.env_remove(name);
            }
        }
        let status = match home {
            None => command.status()?,
            // Only a thread with directories of its own can go to another namespace.
            Some(home) => std::thread::scope(|scope| {
                let there = scope.spawn(|| {
                    const DIRECTORIES: u32 = 0x200;
                    bu_sys::namespace::unshare(DIRECTORIES)?;
                    bu_sys::namespace::setns(home.as_fd(), bu_sys::namespace::NEWNS)?;
                    command.status()
                });
                let failed = |_| Err(io::ErrorKind::Other.into());
                there.join().unwrap_or_else(failed)
            })?,
        };
        Ok(status.code().map_or(255, |code| code as u8))
    }
}
