//! The login classes of FreeBSD: what login.conf(5) gives an account by its class in
//! master.passwd(5). The system's library reads both, with login_cap(3), login_class(3),
//! and login_ok(3). Other systems have none, and there each answer is that of an account
//! without a class.
use std::ffi::OsString;

/// How much of a class `enter` sets for this process and what it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// The limits, the priority, the processors, and the class itself.
    Limits,
    /// The same, and the name of the session's user, which getlogin(2) gives. The caller
    /// leads a session of its own.
    Session,
}

/// Set for this process what the class of `user` says. It takes root's rights, and comes
/// before the change to the user's.
pub fn enter(user: &str, depth: Depth) -> std::io::Result<()> {
    imp::enter(user, depth)
}
/// The variables that the class gives a login of `user`, with PATH.
pub fn variables(user: &str) -> Vec<(OsString, OsString)> {
    imp::variables(user)
}
/// What the class of `user` has under a name. An account that is not there has nothing.
pub fn text(user: &str, name: &str) -> Option<String> {
    imp::text(imp::Of::User(user), name)
}
/// The same for a class by its own name. An empty one is `default`.
pub fn class_text(class: &[u8], name: &str) -> Option<String> {
    imp::text(imp::Of::Class(class), name)
}
/// Whether the class of `user` has a flag.
pub fn flag(user: &str, name: &str) -> bool {
    imp::flag(user, name)
}
/// A length of time that a class has, if it is there and has an end.
pub fn seconds(class: &[u8], name: &str) -> Option<u64> {
    imp::seconds(class, name)
}
/// Why a login of `user` may not begin now, on this terminal, and from this address, if
/// the class says so. Nobody asks for the name of the host, so a class that shuts out
/// hosts by their names lets none in.
pub fn refusal(user: &str, terminal: Option<&str>, address: Option<&str>) -> Option<&'static str> {
    imp::refusal(user, terminal, address)
}

#[cfg(not(target_os = "freebsd"))]
mod imp {
    use super::{Depth, OsString};
    pub enum Of<'a> {
        User(#[allow(dead_code)] &'a str),
        Class(#[allow(dead_code)] &'a [u8]),
    }
    pub fn enter(_: &str, _: Depth) -> std::io::Result<()> {
        Ok(())
    }
    pub fn variables(_: &str) -> Vec<(OsString, OsString)> {
        Vec::new()
    }
    pub fn text(_: Of, _: &str) -> Option<String> {
        None
    }
    pub fn flag(_: &str, _: &str) -> bool {
        false
    }
    pub fn seconds(_: &[u8], _: &str) -> Option<u64> {
        None
    }
    pub fn refusal(_: &str, _: Option<&str>, _: Option<&str>) -> Option<&'static str> {
        None
    }
}

#[cfg(target_os = "freebsd")]
mod imp {
    use super::{Depth, OsString};
    use std::{
        ffi::{c_char, c_void, CStr, CString},
        io,
        ptr::NonNull,
        sync::{Mutex, MutexGuard},
    };

    /// login_cap_t of login_cap.h, which only the library makes and reads.
    type LoginCap = c_void;
    #[link(name = "util")]
    extern "C" {
        fn login_getclass(name: *const c_char) -> *mut LoginCap;
        fn login_getpwclass(user: *const c_void) -> *mut LoginCap;
        fn login_close(class: *mut LoginCap);
        fn login_getcapstr(
            class: *mut LoginCap,
            name: *const c_char,
            usual: *const c_char,
            wrong: *const c_char,
        ) -> *const c_char;
        fn login_getcapbool(class: *mut LoginCap, name: *const c_char, usual: i32) -> i32;
        fn login_getcaptime(class: *mut LoginCap, name: *const c_char, usual: i64, wrong: i64) -> i64;
        fn auth_ttyok(class: *mut LoginCap, terminal: *const c_char) -> i32;
        fn auth_hostok(class: *mut LoginCap, host: *const c_char, address: *const c_char) -> i32;
        fn auth_timeok(class: *mut LoginCap, now: i64) -> i32;
        fn setusercontext(class: *mut LoginCap, user: *const c_void, uid: u32, flags: u32) -> i32;
    }
    extern "C" {
        fn getpwnam(name: *const c_char) -> *const c_void;
    }
    const LOGIN_SETLOGIN: u32 = 0x2;
    const LOGIN_SETPATH: u32 = 0x4;
    const LOGIN_SETPRIORITY: u32 = 0x8;
    const LOGIN_SETRESOURCES: u32 = 0x10;
    const LOGIN_SETENV: u32 = 0x80;
    const LOGIN_SETMAC: u32 = 0x100;
    const LOGIN_SETCPUMASK: u32 = 0x200;
    const LOGIN_SETLOGINCLASS: u32 = 0x400;

    /// The library has one record for the last user and one buffer for the last value, so
    /// one thread at a time asks it.
    static ASKING: Mutex<()> = Mutex::new(());

    pub enum Of<'a> {
        User(&'a str),
        Class(&'a [u8]),
    }
    struct Class {
        class: NonNull<LoginCap>,
        /// The record of getpwnam(3), or null.
        user: *const c_void,
        _asking: MutexGuard<'static, ()>,
    }
    impl Class {
        fn of(which: Of) -> Option<Self> {
            let asking = ASKING.lock().ok()?;
            let (user, class) = match which {
                Of::User(name) => {
                    let name = CString::new(name).ok()?;
                    // SAFETY: getpwnam(3) reads the name. Its record stays until the next
                    // call, and the lock that this keeps lets no other one in here.
                    let user = unsafe { getpwnam(name.as_ptr()) };
                    if user.is_null() {
                        return None;
                    }
                    // SAFETY: the record is that of getpwnam, not null, and only read.
                    (user, unsafe { login_getpwclass(user) })
                }
                Of::Class(name) => {
                    let name = CString::new(name).ok()?;
                    // SAFETY: login_getclass(3) only reads the name.
                    (std::ptr::null(), unsafe { login_getclass(name.as_ptr()) })
                }
            };
            Some(Self { class: NonNull::new(class)?, user, _asking: asking })
        }
        fn text(&self, name: &str) -> Option<String> {
            let name = CString::new(name).ok()?;
            let none = std::ptr::null();
            // SAFETY: the class is open, the name is read, and the two others are only
            // given back. The answer is one of them or a string of the library, which stays
            // until the next question, and this one holds the lock.
            let found = unsafe {
                let found = login_getcapstr(self.class.as_ptr(), name.as_ptr(), none, none);
                (!found.is_null()).then(|| CStr::from_ptr(found))
            };
            found.map(|text| text.to_string_lossy().into_owned())
        }
        fn enter(&self, flags: u32) -> i32 {
            // SAFETY: the class is open, and the record is that of getpwnam and is read.
            // Without LOGIN_SETUSER the number has no use.
            unsafe { setusercontext(self.class.as_ptr(), self.user, 0, flags) }
        }
    }
    impl Drop for Class {
        fn drop(&mut self) {
            // SAFETY: the class is open, and nobody uses it after this.
            unsafe { login_close(self.class.as_ptr()) }
        }
    }

    pub fn enter(user: &str, depth: Depth) -> io::Result<()> {
        let class = Class::of(Of::User(user)).ok_or(io::ErrorKind::NotFound)?;
        let limits =
            LOGIN_SETPRIORITY | LOGIN_SETRESOURCES | LOGIN_SETMAC | LOGIN_SETCPUMASK | LOGIN_SETLOGINCLASS;
        let own = if depth == Depth::Session { LOGIN_SETLOGIN } else { 0 };
        match class.enter(limits | own) {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// The library sets them in this process. So its own go away for the moment of the
    /// call, and come back after it.
    pub fn variables(user: &str) -> Vec<(OsString, OsString)> {
        let Some(class) = Class::of(Of::User(user)) else {
            return Vec::new();
        };
        let own: Vec<_> = std::env::vars_os().collect();
        let clear = |all: &[(OsString, OsString)]| all.iter().for_each(|(name, _)| std::env::remove_var(name));
        clear(&own);
        class.enter(LOGIN_SETPATH | LOGIN_SETENV);
        let found: Vec<_> = std::env::vars_os().collect();
        clear(&found);
        own.iter().for_each(|(name, value)| std::env::set_var(name, value));
        found
    }
    pub fn text(which: Of, name: &str) -> Option<String> {
        Class::of(which)?.text(name)
    }
    pub fn flag(user: &str, name: &str) -> bool {
        let (class, name) = (Class::of(Of::User(user)), CString::new(name));
        let (Some(class), Ok(name)) = (class, name) else {
            return false;
        };
        // SAFETY: the class is open, and the name is read.
        unsafe { login_getcapbool(class.class.as_ptr(), name.as_ptr(), 0) != 0 }
    }
    pub fn seconds(class: &[u8], name: &str) -> Option<u64> {
        let (class, name) = (Class::of(Of::Class(class))?, CString::new(name).ok()?);
        // SAFETY: the class is open, and the name is read.
        let time = unsafe { login_getcaptime(class.class.as_ptr(), name.as_ptr(), 0, 0) };
        // The largest number stands for no end.
        u64::try_from(time).ok().filter(|time| (1..i64::MAX as u64).contains(time))
    }
    pub fn refusal(user: &str, terminal: Option<&str>, address: Option<&str>) -> Option<&'static str> {
        const UNKNOWN: Option<&str> = Some("login class unknown");
        let Some(class) = Class::of(Of::User(user)) else {
            return UNKNOWN;
        };
        let own = class.class.as_ptr();
        if let Some(terminal) = terminal {
            let Ok(terminal) = CString::new(terminal) else { return UNKNOWN };
            // SAFETY: the class is open, and the name is read.
            if unsafe { auth_ttyok(own, terminal.as_ptr()) } == 0 {
                return Some("terminal not allowed");
            }
        }
        if let Some(address) = address {
            let number = |b: u8| b.is_ascii_hexdigit() || b"*?[]!-.:, \t".contains(&b);
            let named = class.text("host.deny").is_some_and(|list| !list.bytes().all(number));
            let Ok(address) = CString::new(address) else { return UNKNOWN };
            // SAFETY: the class is open, the address is read, and null stands for no name.
            if named || unsafe { auth_hostok(own, std::ptr::null(), address.as_ptr()) } == 0 {
                return Some("host not allowed");
            }
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        // SAFETY: the class is open, and the time is a number.
        if unsafe { auth_timeok(own, now.unwrap_or_default().as_secs() as i64) } == 0 {
            return Some("time not allowed");
        }
        None
    }
}
