//! execvp(3) as Debian's C library has it, for every build. The standard library calls it for
//! each command that is started after a fork or in the place of this process. A file without
//! `#!` that the kernel takes for no program is a script of /bin/sh then, and the C library of a
//! static build says that it cannot be started.
use crate::errno::ENOEXEC;
use std::{
    ffi::{c_char, CStr},
    io, ptr,
};

const ENOENT: i32 = 2;
const EACCES: i32 = 13;
const ENOTDIR: i32 = 20;
const ENAMETOOLONG: i32 = 36;
const PATH_MAX: usize = 4096;

extern "C" {
    static environ: *const *const c_char;
    fn execve(path: *const c_char, arguments: *const *const c_char, environment: *const *const c_char) -> i32;
    fn mmap(place: *mut u8, size: usize, access: i32, kind: i32, fd: i32, at: i64) -> *mut u8;
    fn munmap(place: *mut u8, size: usize) -> i32;
    #[link_name = "__errno_location"]
    fn slot() -> *mut i32;
}

/// New memory of the system, all zeros, or the error.
fn memory(size: usize) -> Result<*mut u8, i32> {
    // SAFETY: mmap(2) gives new memory, private and anonymous (0x22), to read and write (3).
    let new = unsafe { mmap(ptr::null_mut(), size, 3, 0x22, -1, 0) };
    match new as isize {
        -1 => Err(io::Error::last_os_error().raw_os_error().unwrap_or(ENOENT)),
        _ => Ok(new),
    }
}

/// Start one file, or the shell with it. This returns the error.
///
/// # Safety
/// `arguments` and `environment` are arrays of terminated strings that end with a null pointer.
unsafe fn start(
    path: &CStr,
    arguments: *const *const c_char,
    environment: *const *const c_char,
    with_shell: bool,
) -> i32 {
    // SAFETY: the caller answers for the two arrays.
    unsafe { execve(path.as_ptr(), arguments, environment) };
    let why = io::Error::last_os_error().raw_os_error().unwrap_or(ENOENT);
    if why != ENOEXEC || !with_shell {
        return why;
    }
    let mut count = 0;
    // SAFETY: the null pointer ends the array, and nothing is read behind it.
    while unsafe { !(*arguments.add(count)).is_null() } {
        count += 1;
    }
    // The name of the shell, the file, what follows the first argument, and a null pointer. This
    // can run between a fork and an exec, where nothing may ask the allocator for memory.
    let size = (count.max(1) + 2) * size_of::<*const c_char>();
    let list = match memory(size) {
        Ok(memory) => memory.cast::<*const c_char>(),
        Err(why) => return why,
    };
    // SAFETY: the memory has room for the two pointers, for the rest of the arguments, and for the
    // null pointer that ends them, and it is zeros where nothing is written.
    unsafe {
        *list = c"/bin/sh".as_ptr();
        *list.add(1) = path.as_ptr();
        ptr::copy_nonoverlapping(arguments.add(1.min(count)), list.add(2), count.saturating_sub(1));
        execve(*list, list, environment);
    }
    let why = io::Error::last_os_error().raw_os_error().unwrap_or(ENOENT);
    // SAFETY: this is the memory from above, and nothing points there any more.
    unsafe { munmap(list.cast(), size) };
    why
}

/// # Safety
/// The two are what execvp(3) wants: a terminated string, and an array of such that ends with a
/// null pointer.
#[no_mangle]
unsafe extern "C" fn execvp(file: *const c_char, arguments: *const *const c_char) -> i32 {
    // SAFETY: the caller answers for the string.
    let name = unsafe { CStr::from_ptr(file) };
    // SAFETY: the caller answers for the arguments, and the environment is the C library's.
    let why = search(name, |path| unsafe { start(path, arguments, environ, true) });
    // SAFETY: the C library returns the calling thread's own errno.
    unsafe { *slot() = why };
    -1
}

/// The search without the shell, which posix_spawnp(3) of the static C library calls. That library
/// has it in one piece with its execvp(3), so the program can have only both from here or neither.
/// posix_spawnp(3) of Debian's starts no shell either.
///
/// # Safety
/// As for `execvp`, and the environment is an array like the arguments.
#[cfg(target_env = "musl")]
#[no_mangle]
unsafe extern "C" fn __execvpe(
    file: *const c_char,
    arguments: *const *const c_char,
    environment: *const *const c_char,
) -> i32 {
    // SAFETY: the caller answers for the string.
    let name = unsafe { CStr::from_ptr(file) };
    // SAFETY: the caller answers for the two arrays.
    let why = search(name, |path| unsafe { start(path, arguments, environment, false) });
    // SAFETY: the C library returns the calling thread's own errno.
    unsafe { *slot() = why };
    -1
}

/// Try each file that a name stands for, until `start` gives an error that ends the search.
fn search(name: &CStr, start: impl Fn(&CStr) -> i32) -> i32 {
    let word = name.to_bytes();
    if word.is_empty() {
        return ENOENT;
    }
    if word.contains(&b'/') {
        return start(name);
    }
    // std's lock on the environment is not taken here: another thread may have held it at the fork.
    let folders = variable(b"PATH=").unwrap_or(b"/bin:/usr/bin");
    let longest = folders.split(|&b| b == b':').map(<[u8]>::len).max().unwrap_or(0) + word.len();
    // posix_spawn(3) of the static C library gives a child a stack of a few KiB, and this has its
    // turn there. So a path that is not a short one has other memory.
    let mut short = [0; 256];
    if longest + 2 <= short.len() {
        return each(folders, word, &mut short, start);
    }
    match memory(PATH_MAX) {
        Ok(long) => {
            // SAFETY: the memory is new, of this size, zeros, and nobody else's until munmap(2).
            let why = each(folders, word, unsafe { std::slice::from_raw_parts_mut(long, PATH_MAX) }, start);
            // SAFETY: as above, and the slice is gone.
            unsafe { munmap(long, PATH_MAX) };
            why
        }
        Err(why) => why,
    }
}

/// The search in the folders of a list, with room for a path.
fn each(folders: &[u8], word: &[u8], path: &mut [u8], start: impl Fn(&CStr) -> i32) -> i32 {
    let mut last = ENOENT;
    for folder in folders.split(|&b| b == b':') {
        let slash: &[u8] = if folder.is_empty() { b"" } else { b"/" };
        let mut end = 0;
        if folder.len() + slash.len() + word.len() >= path.len() {
            continue;
        }
        path.fill(0);
        for part in [folder, slash, word] {
            path[end..end + part.len()].copy_from_slice(part);
            end += part.len();
        }
        let Ok(whole) = CStr::from_bytes_until_nul(path) else { continue };
        match start(whole) {
            ENOENT | ENOTDIR => {}
            // Go on looking, but report this if nothing else is found.
            EACCES => last = EACCES,
            why => return why,
        }
    }
    if last == ENOENT && word.len() > 255 {
        return ENAMETOOLONG;
    }
    last
}

/// What a variable of the environment holds, by its name and the equals sign.
fn variable(name: &[u8]) -> Option<&'static [u8]> {
    // SAFETY: the environment of the C library is an array of terminated strings that ends with a
    // null pointer, or it is null. A program changes it before it starts another one, not while.
    unsafe {
        let mut at = environ;
        while !at.is_null() && !(*at).is_null() {
            if let Some(value) = CStr::from_ptr(*at).to_bytes().strip_prefix(name) {
                return Some(value);
            }
            at = at.add(1);
        }
    }
    None
}
