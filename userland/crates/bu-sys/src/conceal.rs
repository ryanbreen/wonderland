//! A password in an argument, which everyone who lists the processes could read.
use std::{env, os::unix::ffi::OsStrExt};

/// Show the end of an argument of this process, `secret`, as asterisks to whoever lists it.
/// `from_end` is 1 for the last argument. This does nothing on Breenix, whose list keeps what
/// a program was started with, or where the argument has another end. Call it before the
/// process has a second thread.
pub fn conceal(from_end: usize, secret: &[u8]) {
    let args: Vec<_> = env::args_os().collect();
    let Some(index) = args.len().checked_sub(from_end) else {
        return;
    };
    let found = args.get(index).map(|arg| arg.as_bytes());
    if !secret.is_empty() && found.is_some_and(|arg| arg.ends_with(secret)) {
        // Without it the password stays readable, and nothing else changes.
        let _ = show(&args, index, secret.len());
    }
}

/// The arguments lie one after the other in memory, each with a NUL at its end. proc(5) has
/// the address of the first, arg_start, as field 48 of /proc/self/stat, and the program can
/// write there through /proc/self/mem.
#[cfg(target_os = "linux")]
fn show(args: &[std::ffi::OsString], index: usize, size: usize) -> std::io::Result<()> {
    use std::{fs, os::unix::fs::FileExt};
    let wrong = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let stat = fs::read("/proc/self/stat")?;
    // The name of the program is in parentheses, and can hold spaces and parentheses.
    let named = stat.iter().rposition(|b| *b == b')').ok_or_else(wrong)?;
    let mut fields = stat[named + 1..].split(|b| *b == b' ').skip(1);
    let start = fields
        .nth(45)
        .and_then(|field| std::str::from_utf8(field).ok());
    let start: u64 = start.and_then(|text| text.parse().ok()).ok_or_else(wrong)?;
    let end: usize = args[..=index].iter().map(|arg| arg.len() + 1).sum();
    let place = end - 1 - size;
    let memory = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/proc/self/mem")?;
    let mut there = vec![0; size + 1];
    memory.read_exact_at(&mut there, start + place as u64)?;
    if !args[index].as_bytes().ends_with(&there[..size]) || there[size] != 0 {
        return Err(wrong());
    }
    memory.write_all_at(&vec![b'*'; size], start + place as u64)
}

/// ps(1) reads the strings that the program was given, which it can write to.
#[cfg(target_os = "macos")]
fn show(args: &[std::ffi::OsString], index: usize, size: usize) -> std::io::Result<()> {
    use std::ffi::c_char;
    extern "C" {
        fn _NSGetArgv() -> *mut *mut *mut c_char;
    }
    let length = args[index].len();
    // SAFETY: crt_externs.h declares it, and it returns the address of main's argv, which has
    // a string for each argument that std counted. ISO C 5.1.2.2.1 says that a program may
    // change those strings, which last as long as it runs. This one has `length` bytes, of
    // which the last `size` are written, and no other thread reads them. Std only copies them.
    unsafe {
        let argument = *(*_NSGetArgv()).add(index);
        argument
            .add(length - size)
            .cast::<u8>()
            .write_bytes(b'*', size);
    }
    Ok(())
}

/// setproctitle(3) replaces the whole list, with a space between two arguments.
#[cfg(target_os = "freebsd")]
fn show(args: &[std::ffi::OsString], index: usize, size: usize) -> std::io::Result<()> {
    use std::{
        ffi::{c_char, CString},
        sync::Mutex,
    };
    extern "C" {
        fn setproctitle(format: *const c_char, ...);
    }
    static LIST: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
    let mut list = LIST.lock().unwrap_or_else(|error| error.into_inner());
    if list.is_empty() {
        list.extend(args.iter().map(|arg| arg.as_bytes().to_vec()));
    }
    let length = list[index].len();
    list[index][length - size..].fill(b'*');
    let title = CString::new(list.join(&b' '))?;
    // SAFETY: both are strings with a NUL at their end, the format takes one string, and the
    // call copies them. Its dash keeps the name of the program from the title. Std has no title.
    unsafe { setproctitle(c"-%s".as_ptr(), title.as_ptr()) };
    Ok(())
}

#[cfg(target_os = "breenix")]
fn show(_: &[std::ffi::OsString], _: usize, _: usize) -> std::io::Result<()> {
    Ok(())
}

#[cfg(all(test, not(target_os = "breenix")))]
#[test]
fn a_child_hides_the_end_of_an_argument() {
    use std::process::Command;
    // The child is this test again. It hides the secret and lists itself.
    let secret = b"--secret";
    if env::args_os()
        .last()
        .is_some_and(|arg| arg.as_bytes() == secret)
    {
        conceal(1, b"secret");
        conceal(2, b"another end");
        #[cfg(target_os = "linux")]
        let own = {
            let list = std::fs::read("/proc/self/cmdline").unwrap();
            let list = list.strip_suffix(b"\0").unwrap_or(&list);
            list.split(|&b| b == 0).collect::<Vec<_>>().join(&b' ')
        };
        #[cfg(not(target_os = "linux"))]
        let own = crate::procinfo::arguments(std::process::id())
            .unwrap()
            .join(&b' ');
        assert!(
            own.ends_with(b" -- --******"),
            "{}",
            String::from_utf8_lossy(&own)
        );
        assert_eq!(env::args_os().count(), 5);
        return;
    }
    let name = "conceal::a_child_hides_the_end_of_an_argument";
    let child = Command::new(env::current_exe().unwrap())
        .args([name, "--exact", "--", "--secret"])
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
}
