//! The command changes credentials in a single-threaded child.
use super::checked;
use std::{
    ffi::{CStr, OsStr},
    io,
    os::unix::ffi::OsStrExt,
};

pub fn chroot(path: &CStr) -> io::Result<()> {
    std::os::unix::fs::chroot(OsStr::from_bytes(path.to_bytes()))
}

pub fn setgroups(groups: &[u32]) -> io::Result<()> {
    // The effective group of macOS is the first of the supplementary groups, so
    // it goes in front of the list. Without it, this call would change it.
    #[cfg(target_os = "macos")]
    let own = crate::effective_gid();
    #[cfg(target_os = "macos")]
    let groups: &[u32] = &[&[own], &*groups.iter().copied().filter(|&id| id != own).collect::<Vec<_>>()].concat();
    extern "C" {
        // setgroups(2) uses size_t on Linux and int on the other hosts.
        #[cfg(target_os = "linux")]
        fn setgroups(count: usize, groups: *const u32) -> i32;
        #[cfg(not(target_os = "linux"))]
        fn setgroups(count: i32, groups: *const u32) -> i32;
    }
    #[cfg(target_os = "linux")]
    let count = groups.len();
    #[cfg(not(target_os = "linux"))]
    let count = groups
        .len()
        .try_into()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: setgroups(2) only reads count IDs, the length of the live
    // slice. Std has only an unstable equivalent.
    checked(unsafe { setgroups(count, groups.as_ptr()) })
}

/// Take the groups of an account, which are `groups`. macOS looks them up by
/// name and `gid`, because its kernel holds only 16 of them and has to know
/// whose they are to find the others.
pub fn take_account_groups(name: &[u8], gid: u32, groups: &[u32]) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let _ = groups;
        apple::initgroups(name, gid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (name, gid);
        setgroups(groups)
    }
}

/// Start a command as a user with that group and no other. The caller is root.
pub fn run_as(command: &mut std::process::Command, uid: u32, gid: u32) {
    use std::os::unix::process::CommandExt;
    #[cfg(not(target_os = "macos"))]
    command.uid(uid).gid(gid);
    // Std empties the list of supplementary groups after it sets the group,
    // which on macOS makes the effective group 0 again.
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn setgroups(count: i32, groups: *const u32) -> i32;
        }
        let take = move || {
            setgid(gid)?;
            // SAFETY: setgroups(2) reads one ID, which is live.
            checked(unsafe { setgroups(1, &gid) })?;
            setuid(uid)
        };
        // SAFETY: the callback only makes system calls, and allocates nothing.
        unsafe { command.pre_exec(take) };
    }
}

pub fn setuid(id: u32) -> io::Result<()> {
    extern "C" {
        fn setuid(id: u32) -> i32;
    }
    // SAFETY: setuid(2) takes one integer. Std cannot change the IDs of the
    // running process.
    checked(unsafe { setuid(id) })
}
pub fn setgid(id: u32) -> io::Result<()> {
    extern "C" {
        fn setgid(id: u32) -> i32;
    }
    // SAFETY: setgid(2) takes one integer. Std cannot change the IDs of the
    // running process.
    checked(unsafe { setgid(id) })
}

#[cfg(not(target_os = "macos"))]
pub fn setresuid(real: u32, effective: u32, saved: u32) -> io::Result<()> {
    extern "C" {
        fn setresuid(r: u32, e: u32, s: u32) -> i32;
    }
    // SAFETY: setresuid(2) takes three integers. Std cannot change the IDs
    // of the running process.
    checked(unsafe { setresuid(real, effective, saved) })
}
#[cfg(not(target_os = "macos"))]
pub fn setresgid(real: u32, effective: u32, saved: u32) -> io::Result<()> {
    extern "C" {
        fn setresgid(r: u32, e: u32, s: u32) -> i32;
    }
    // SAFETY: setresgid(2) takes three integers. Std cannot change the IDs
    // of the running process.
    checked(unsafe { setresgid(real, effective, saved) })
}
#[cfg(target_os = "macos")]
pub use apple::{setresgid, setresuid};

/// macOS has no call that sets the three IDs at once. Its setuid(2),
/// seteuid(2), and setreuid(2), and the same three for groups, reach every
/// combination that a command here asks for.
#[cfg(target_os = "macos")]
mod apple {
    use super::checked;
    use std::{ffi::CString, io};

    extern "C" {
        fn setuid(id: u32) -> i32;
        fn setgid(id: u32) -> i32;
        fn seteuid(id: u32) -> i32;
        fn setegid(id: u32) -> i32;
        fn setreuid(real: u32, effective: u32) -> i32;
        fn setregid(real: u32, effective: u32) -> i32;
        #[link_name = "initgroups"]
        fn init_groups(name: *const i8, group: i32) -> i32;
    }

    /// The user IDs of the process, or its group IDs.
    struct Ids {
        group: bool,
    }

    impl Ids {
        fn read(&self) -> io::Result<[u32; 3]> {
            crate::privilege::ids(self.group)
        }
        fn all(&self, id: u32) -> io::Result<()> {
            // SAFETY: setgid(2) and setuid(2) take one integer. Std cannot
            // change the IDs of the running process.
            checked(unsafe { if self.group { setgid(id) } else { setuid(id) } })
        }
        fn effective(&self, id: u32) -> io::Result<()> {
            // SAFETY: setegid(2) and seteuid(2) take one integer, as above.
            checked(unsafe { if self.group { setegid(id) } else { seteuid(id) } })
        }
        fn both(&self, real: u32, effective: u32) -> io::Result<()> {
            // SAFETY: setregid(2) and setreuid(2) take two integers, as above.
            checked(unsafe { if self.group { setregid(real, effective) } else { setreuid(real, effective) } })
        }
        fn set(&self, wanted: [u32; 3]) -> io::Result<()> {
            let now = self.read()?;
            let [real, effective, saved] = wanted;
            if now == wanted {
                return Ok(());
            }
            if (now[0], now[2]) == (real, saved) {
                self.effective(effective)?;
            } else if real == effective && effective == saved {
                self.all(real)?;
            } else if effective == saved {
                self.both(real, effective)?;
            } else if self.group || saved == 0 || effective == real {
                // The saved ID follows the effective one, which then moves.
                self.both(real, saved)?;
                self.effective(effective)?;
            } else {
                return Err(io::ErrorKind::Unsupported.into());
            }
            if self.read()? != wanted {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(())
        }
    }

    pub fn setresuid(real: u32, effective: u32, saved: u32) -> io::Result<()> {
        Ids { group: false }.set([real, effective, saved])
    }
    pub fn setresgid(real: u32, effective: u32, saved: u32) -> io::Result<()> {
        Ids { group: true }.set([real, effective, saved])
    }
    /// Take every group of an account. The kernel holds 16, and asks the
    /// directory service about the others.
    pub fn initgroups(name: &[u8], group: u32) -> io::Result<()> {
        let name = CString::new(name)?;
        // SAFETY: initgroups(3) reads the terminated name, which outlives the
        // call. The ID keeps its bits, as gid_t does in that signature.
        checked(unsafe { init_groups(name.as_ptr().cast(), group as i32) })
    }
}
