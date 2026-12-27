//! A password in an argument, which everyone who lists the processes could read.
use std::{env, os::unix::ffi::OsStrExt};

/// Show the end of an argument of this process, `secret`, as asterisks to whoever lists it.
/// `from_end` is 1 for the last argument. This does nothing where the argument has another end.
/// It also does nothing on Linux, macOS, and Breenix once the process has a second thread, which
/// could be reading the argument.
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

/// The name under which this process shows to whoever lists the processes, on Linux and Breenix
/// alone.
/// The variables of the environment lie where a long name goes, so that a program reads the
/// ones it needs first. Like `conceal`, it does nothing where there is a second thread.
pub struct Title {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    place: Option<Place>,
}
#[cfg(any(target_os = "linux", target_os = "breenix"))]
struct Place {
    memory: Memory,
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
            #[cfg(any(target_os = "linux", target_os = "breenix"))]
            place: Place::new().ok(),
        }
    }
    pub fn set(&self, name: &str) {
        // Without it the process keeps its old name, and nothing else changes.
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        let _ = self.place.as_ref().map(|place| place.set(name.as_bytes()));
        #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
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
#[cfg(any(target_os = "linux", target_os = "breenix"))]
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
        // The very last byte stays the NUL that ends every string there.
        let count = name.len().min(self.room.saturating_sub(1));
        let mut title = name[..count].to_vec();
        title.resize(self.own.max(count + 1), 0);
        self.memory.write_all_at(&title, self.start)
    }
}
/// This process's memory, and fields of /proc/self/stat with addresses in it.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn memory<const COUNT: usize>(numbers: [usize; COUNT]) -> std::io::Result<(Memory, [u64; COUNT])> {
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
    #[cfg(target_os = "linux")]
    let memory = Memory::open()?;
    #[cfg(target_os = "breenix")]
    let memory = {
        let mut limits = [0; 4];
        for (limit, number) in limits.iter_mut().zip(48..) {
            *limit = field(number).ok_or_else(wrong)?;
        }
        let [start, end, more, last] = limits;
        let end = if more == end { last } else { end };
        Memory { start, end }
    };
    Ok((memory, places))
}

/// The strings that the kernel put above the stack, by their addresses. A wrong address is an
/// error on Linux, whose /proc/self/mem looks at each.
#[cfg(target_os = "linux")]
struct Memory(std::fs::File);
#[cfg(target_os = "linux")]
impl Memory {
    fn open() -> std::io::Result<Self> {
        let mut options = std::fs::OpenOptions::new();
        let file = options.read(true).write(true).open("/proc/self/mem")?;
        Ok(Self(file))
    }
    fn read_exact_at(&self, out: &mut [u8], at: u64) -> std::io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(&self.0, out, at)
    }
    fn write_all_at(&self, bytes: &[u8], at: u64) -> std::io::Result<()> {
        std::os::unix::fs::FileExt::write_all_at(&self.0, bytes, at)
    }
}
/// Breenix has no such file, so there the addresses that the kernel tells are the limits.
#[cfg(target_os = "breenix")]
struct Memory {
    start: u64,
    end: u64,
}
#[cfg(target_os = "breenix")]
impl Memory {
    fn place(&self, at: u64, size: usize) -> std::io::Result<*mut u8> {
        let end = at.checked_add(size as u64);
        match self.start != 0 && at >= self.start && end.is_some_and(|end| end <= self.end) {
            true => Ok(std::ptr::with_exposed_provenance_mut(at as usize)),
            false => Err(std::io::ErrorKind::InvalidInput.into()),
        }
    }
    fn read_exact_at(&self, out: &mut [u8], at: u64) -> std::io::Result<()> {
        let from = self.place(at, out.len())?;
        // SAFETY: `place` checked that all of it lies between the two addresses, where the
        // kernel put the strings of this process, which stay there and can be read and written
        // for as long as it runs. `out` is memory of its own. No other thread writes there:
        // `memory` found this one alone.
        unsafe { from.copy_to_nonoverlapping(out.as_mut_ptr(), out.len()) };
        Ok(())
    }
    fn write_all_at(&self, bytes: &[u8], at: u64) -> std::io::Result<()> {
        let to = self.place(at, bytes.len())?;
        // SAFETY: as above. ISO C 5.1.2.2.1 lets a program change these strings. Std only
        // copies them, and the last of them keeps its NUL, so whoever reads one still finds an
        // end.
        unsafe { to.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
        Ok(())
    }
}

/// The arguments lie one after the other in memory, each with a NUL at its end. proc(5) has
/// the address of the first, arg_start, as field 48 of /proc/self/stat. Field 20 is the number of
/// threads.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn show(args: &[std::ffi::OsString], index: usize, size: usize) -> std::io::Result<()> {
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
