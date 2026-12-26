//! A password in an argument, which everyone who lists the processes could read.
use std::{env, os::unix::ffi::OsStrExt};

/// Show the end of an argument of this process, `secret`, as asterisks to whoever lists it.
/// `from_end` is 1 for the last argument. This does nothing on Breenix, whose list keeps what
/// a program was started with, or where the argument has another end. It also does nothing on
/// Linux and macOS once the process has a second thread, which could be reading the argument.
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

/// The name under which this process shows to whoever lists the processes, on Linux alone.
/// The variables of the environment lie where a long name goes, so that a program reads the
/// ones it needs first. Like `conceal`, it does nothing where there is a second thread.
pub struct Title {
    #[cfg(target_os = "linux")]
    place: Option<Place>,
}
#[cfg(target_os = "linux")]
struct Place {
    memory: std::fs::File,
    start: u64,
    /// What the arguments take, and what they and the environment do.
    own: usize,
    room: usize,
}
impl Title {
    /// Find its place, which a process that gives up its rights can no longer do after that.
    /// A child of fork() has a place of its own to find.
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            place: Place::new().ok(),
        }
    }
    pub fn set(&self, name: &str) {
        // Without it the process keeps its old name, and nothing else changes.
        #[cfg(target_os = "linux")]
        let _ = self.place.as_ref().map(|place| place.set(name.as_bytes()));
        #[cfg(not(target_os = "linux"))]
        let _ = name;
    }
}
impl Default for Title {
    fn default() -> Self {
        Self::new()
    }
}
/// proc(5) shows what is between arg_start and arg_end. A NUL that is no longer at the end
/// tells it that the name goes on in the environment, whose place is in fields 50 and 51.
#[cfg(target_os = "linux")]
impl Place {
    fn new() -> std::io::Result<Self> {
        let (memory, [start, end, more, last]) = memory([48, 49, 50, 51])?;
        let own = usize::try_from(end - start).unwrap_or(0);
        let room = match more == end && last > more {
            true => usize::try_from(last - start).unwrap_or(0),
            false => own,
        };
        Ok(Self {
            memory,
            start,
            own,
            room,
        })
    }
    fn set(&self, name: &[u8]) -> std::io::Result<()> {
        use std::os::unix::fs::FileExt;
        // The very last byte stays the NUL that ends every string there.
        let count = name.len().min(self.room.saturating_sub(1));
        let mut title = name[..count].to_vec();
        title.resize(self.own.max(count + 1), 0);
        self.memory.write_all_at(&title, self.start)
    }
}
/// This process's memory, and fields of /proc/self/stat with addresses in it.
#[cfg(target_os = "linux")]
fn memory<const COUNT: usize>(
    numbers: [usize; COUNT],
) -> std::io::Result<(std::fs::File, [u64; COUNT])> {
    let wrong = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let stat = std::fs::read("/proc/self/stat")?;
    // The name of the program is in parentheses, and can hold spaces and parentheses.
    let named = stat.iter().rposition(|b| *b == b')').ok_or_else(wrong)?;
    let rest = std::str::from_utf8(&stat[named + 1..]).map_err(|_| wrong())?;
    let fields: Vec<_> = rest.split_whitespace().collect();
    // The first of them is field 3.
    let field = |number: usize| fields.get(number - 3)?.parse::<u64>().ok();
    if field(20) != Some(1) {
        return Err(std::io::ErrorKind::ResourceBusy.into());
    }
    let mut places = [0; COUNT];
    for (place, number) in places.iter_mut().zip(numbers) {
        *place = field(number).ok_or_else(wrong)?;
    }
    let memory = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/proc/self/mem")?;
    Ok((memory, places))
}

/// The arguments lie one after the other in memory, each with a NUL at its end. proc(5) has
/// the address of the first, arg_start, as field 48 of /proc/self/stat, and the program can
/// write there through /proc/self/mem. Field 20 is the number of threads.
#[cfg(target_os = "linux")]
fn show(args: &[std::ffi::OsString], index: usize, size: usize) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    let (memory, [start]) = memory([48])?;
    let end: usize = args[..=index].iter().map(|arg| arg.len() + 1).sum();
    let place = end - 1 - size;
    let mut there = vec![0; size + 1];
    memory.read_exact_at(&mut there, start + place as u64)?;
    if !args[index].as_bytes().ends_with(&there[..size]) || there[size] != 0 {
        return Err(std::io::ErrorKind::InvalidData.into());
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
    if crate::procinfo::task(std::process::id())?
        .counters
        .is_none_or(|counters| counters.threads != 1)
    {
        return Err(std::io::ErrorKind::ResourceBusy.into());
    }
    // SAFETY: crt_externs.h declares it, and it returns the address of main's argv, which has
    // a string for each argument that std counted. ISO C 5.1.2.2.1 says that a program may
    // change those strings, which last as long as it runs. This one has `length` bytes, of
    // which the last `size` are written. By the check above, no other thread reads them. Std
    // only copies them.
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
    // call copies them. Its dash keeps the name of the program from the title.
    unsafe { setproctitle(c"-%s".as_ptr(), title.as_ptr()) };
    Ok(())
}

#[cfg(target_os = "breenix")]
fn show(_: &[std::ffi::OsString], _: usize, _: usize) -> std::io::Result<()> {
    Ok(())
}
