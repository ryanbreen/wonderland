//! The system's password hashing library, for the methods that this project has
//! no code for. The interface is the one that crypt(3), crypt(5), and dlopen(3)
//! describe. Only a Linux program that links the C library dynamically can load
//! it: on another system, and in a static program, [`crypt`] has no answer.
use crate::accounts::session::Secret;

/// Whether this build can load the library, if the system has it.
pub const LOADS: bool = cfg!(all(target_os = "linux", not(target_feature = "crt-static")));

/// Why there is no hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The phrase is too long for the library, or has a NUL.
    Phrase,
    /// There is no library, or it does not take the setting.
    Setting,
}

/// Hash `phrase` as `setting` says.
pub fn crypt(phrase: &[u8], setting: &[u8]) -> Result<Secret, Refusal> {
    imp::crypt(phrase, setting)
}

#[cfg(not(all(target_os = "linux", not(target_feature = "crt-static"))))]
mod imp {
    use super::{Refusal, Secret};
    pub fn crypt(_: &[u8], _: &[u8]) -> Result<Secret, Refusal> {
        Err(Refusal::Setting)
    }
}

#[cfg(all(target_os = "linux", not(target_feature = "crt-static")))]
mod imp {
    use super::{Refusal, Secret};
    use std::{
        ffi::{c_char, c_int, c_ulong, c_void, CStr},
        io, ptr,
        sync::OnceLock,
    };

    /// # Safety
    /// The first two arguments are C strings, and the third is a zeroed `Area`.
    type CryptR = unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void) -> *mut c_char;

    /// Room for a `struct crypt_data`, which the library's own header declares.
    /// crypt(3) gives its size as 32 kB, and as over 128 kB in some other
    /// implementations, and asks for zeros before the first use.
    struct Area(Vec<u128>);
    impl Area {
        const BYTES: usize = 256 * 1024;
        fn new() -> Self {
            Self(vec![0; Self::BYTES / size_of::<u128>()])
        }
    }
    impl Drop for Area {
        fn drop(&mut self) {
            crate::wipe(&mut self.0);
        }
    }

    /// The library, loaded at the first use and kept.
    ///
    /// The names have no slash, so the dynamic linker searches for them, and it
    /// must do so only where the system's administrator puts libraries. Beyond
    /// those directories it looks in LD_LIBRARY_PATH, which it ignores in a
    /// program that runs with more rights than its caller (AT_SECURE). In any
    /// other program that variable has been read by now and cannot be taken
    /// back, so with it the library is not loaded.
    fn library() -> Option<CryptR> {
        extern "C" {
            fn dlopen(name: *const c_char, mode: c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
            fn getauxval(kind: c_ulong) -> c_ulong;
        }
        /// getauxval(3), from linux/auxvec.h.
        const AT_SECURE: c_ulong = 23;
        /// dlopen(3), from dlfcn.h. RTLD_LOCAL, the default, is 0.
        const RTLD_NOW: c_int = 2;
        /// The library that crypt(3) describes, and the name that the older
        /// interface has, which Debian keeps.
        const NAMES: [&CStr; 2] = [c"libcrypt.so.2", c"libcrypt.so.1"];
        static LIBRARY: OnceLock<Option<CryptR>> = OnceLock::new();
        let load = || {
            // SAFETY: [A38] getauxval only reads the process's auxiliary vector.
            let secure = unsafe { getauxval(AT_SECURE) } != 0;
            if !secure && std::env::var_os("LD_LIBRARY_PATH").is_some() {
                return None;
            }
            let handle = NAMES.into_iter().find_map(|name| {
                // SAFETY: [A22] The name is a C string, and the library stays loaded.
                let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
                (!handle.is_null()).then_some(handle)
            })?;
            // SAFETY: [A22] The handle is open, and the name is a C string.
            let found = unsafe { dlsym(handle, c"crypt_r".as_ptr()) };
            if found.is_null() {
                return None;
            }
            // SAFETY: [A22] crypt(3) declares crypt_r with this signature. A pointer to a structure
            // is passed as any other pointer is.
            Some(unsafe { std::mem::transmute::<*mut c_void, CryptR>(found) })
        };
        *LIBRARY.get_or_init(load)
    }

    /// A C string in memory that is wiped. One allocation, so no copy stays.
    fn c_string(bytes: &[u8]) -> Option<Secret> {
        if bytes.contains(&0) {
            return None;
        }
        let mut text = Vec::with_capacity(bytes.len() + 1);
        text.extend_from_slice(bytes);
        text.push(0);
        Some(Secret(text))
    }

    pub fn crypt(phrase: &[u8], setting: &[u8]) -> Result<Secret, Refusal> {
        /// crypt(3): the phrase is too long. The number is from errno(3).
        const ERANGE: i32 = 34;
        let setting = c_string(setting).ok_or(Refusal::Setting)?;
        let crypt_r = library().ok_or(Refusal::Setting)?;
        let phrase = c_string(phrase).ok_or(Refusal::Phrase)?;
        let mut area = Area::new();
        // SAFETY: [A22] Both strings end in a NUL, and the area is zeroed and larger than the
        // structure. All three outlive the call.
        let made = unsafe {
            crypt_r(
                phrase.0.as_ptr().cast(),
                setting.0.as_ptr().cast(),
                ptr::from_mut(area.0.as_mut_slice()).cast(),
            )
        };
        let failure = match io::Error::last_os_error().raw_os_error() {
            Some(ERANGE) => Refusal::Phrase,
            _ => Refusal::Setting,
        };
        if made.is_null() {
            return Err(failure);
        }
        // SAFETY: [A22] A result that is not null is a C string, in the area or in the library's
        // own memory, and nothing changes it before the copy.
        let made = unsafe { CStr::from_ptr(made) }.to_bytes();
        // An invalid hash, which starts with an asterisk, reports a failure.
        if made.is_empty() || made.starts_with(b"*") {
            return Err(failure);
        }
        Ok(Secret(made.to_vec()))
    }
}
