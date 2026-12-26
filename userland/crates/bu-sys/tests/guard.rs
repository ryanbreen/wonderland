//! What docs/UNSAFE.md claims of the system's calls, tried out on the system that runs the
//! tests. A buffer that a call fills lies between bytes that must not change, and one that a
//! call only reads ends at a page that nobody may read. A test shows this for the calls that it
//! makes, on this system and this C library, and for nothing else.
//!
//! The kernel copies a record with checks of its own: past the end of a page that nobody may
//! read, it answers EFAULT and does not stop the process. So `Edge` shows a call that reads too
//! much as a failure of the call, or as the end of the test.
#![cfg(not(target_os = "breenix"))]
use bu_sys::process::terminal_pair;
use std::ffi::{c_char, c_void, CStr, CString};
use std::io::{Read, Seek, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::ptr;

const LINUX: bool = cfg!(target_os = "linux");
const MACOS: bool = cfg!(target_os = "macos");
const AT_FDCWD: i32 = if MACOS { -2 } else { -100 };
const AROUND: usize = 64;

/// Hand `len` bytes to a call, twice, between bytes that must not change. The second time every
/// byte has another value before the call, so a byte that differs afterwards was not written.
#[track_caller]
fn filled<R>(len: usize, call: impl Fn(*mut u8) -> R) -> (R, Vec<u8>, usize) {
    let [first, second] = [0xa5, 0x5a].map(|pattern| {
        // Sixteen-byte words, as aligned as any record is.
        let mut words = vec![[pattern; 16]; (2 * AROUND + len).div_ceil(16)];
        let start = words.as_mut_ptr().cast::<u8>();
        let result = call(start.wrapping_add(AROUND));
        let bytes = words.concat();
        assert!(bytes[..AROUND].iter().all(|&b| b == pattern), "written before the start");
        assert!(bytes[AROUND + len..].iter().all(|&b| b == pattern), "written past the end");
        (result, bytes[AROUND..AROUND + len].to_vec())
    });
    let kept = |at: &usize| first.1[*at] == 0xa5 && second.1[*at] == 0x5a;
    let written = (0..len).rev().find(|at| !kept(at)).map_or(0, |last| last + 1);
    (first.0, first.1, written)
}

fn page() -> usize {
    bu_sys::page_size().unwrap() as usize
}

/// Bytes whose end is the end of the readable memory.
struct Edge(*mut u8, usize, usize);
impl Edge {
    fn new(bytes: &[u8]) -> Self {
        let page = page();
        let room = bytes.len().div_ceil(page).max(1) * page;
        // SAFETY: [local] new pages from mmap, of which the last one is closed. The bytes fit
        // before it.
        unsafe {
            let start = mmap(ptr::null_mut(), room + page, 3, if LINUX { 0x22 } else { 0x1002 }, -1, 0);
            assert!(start as isize != -1);
            assert_eq!(mprotect(start.add(room), page, 0), 0);
            let at = start.add(room - bytes.len());
            ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
            Self(at, start as usize, room + page)
        }
    }
    fn of<T: Copy>(values: &[T]) -> Self {
        // SAFETY: [local] the slice's own bytes; every type given here has no padding.
        Self::new(unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), size_of_val(values)) })
    }
    fn text(text: &CStr) -> Self {
        Self::new(text.to_bytes_with_nul())
    }
    fn at<T>(&self) -> *const T {
        self.0.cast()
    }
}
impl Drop for Edge {
    fn drop(&mut self) {
        // SAFETY: [local] the pages of new, which nobody uses after this.
        unsafe { munmap(self.1 as *mut u8, self.2) };
    }
}

// SAFETY: [A1] each line has the types that the system's headers give the function.
unsafe extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
    fn munmap(addr: *mut u8, len: usize) -> i32;
    fn mincore(addr: *mut u8, len: usize, found: *mut u8) -> i32;
    fn read(fd: i32, bytes: *mut u8, len: usize) -> isize;
    fn write(fd: i32, bytes: *const u8, len: usize) -> isize;
    fn send(fd: i32, bytes: *const u8, len: usize, flags: i32) -> isize;
    fn openat(dir: i32, path: *const c_char, flags: i32, ...) -> i32;
    fn readlinkat(dir: i32, path: *const c_char, bytes: *mut u8, len: usize) -> isize;
    fn symlinkat(target: *const c_char, dir: i32, path: *const c_char) -> i32;
    fn rename(from: *const c_char, to: *const c_char) -> i32;
    fn unlink(path: *const c_char) -> i32;
    fn truncate(path: *const c_char, len: i64) -> i32;
    fn confstr(name: i32, bytes: *mut u8, len: usize) -> usize;
    fn getgroups(len: i32, groups: *mut u32) -> i32;
    fn ttyname_r(fd: i32, name: *mut u8, len: usize) -> i32;
    fn getloadavg(loads: *mut f64, len: i32) -> i32;
    fn clock_gettime(clock: i32, time: *mut u8) -> i32;
    fn clock_getres(clock: i32, time: *mut u8) -> i32;
    fn futimens(fd: i32, times: *const [i64; 4]) -> i32;
    fn utime(path: *const c_char, times: *const [i64; 2]) -> i32;
    fn getitimer(which: i32, timer: *mut u8) -> i32;
    fn getrlimit(which: i32, limit: *mut u8) -> i32;
    fn setrlimit(which: i32, limit: *const u8) -> i32;
    fn getrusage(who: i32, record: *mut u8) -> i32;
    fn wait4(id: i32, status: *mut i32, options: i32, record: *mut u8) -> i32;
    fn uname(record: *mut u8) -> i32;
    fn tcgetattr(fd: i32, record: *mut u8) -> i32;
    fn poll(records: *mut u8, len: Count, wait: i32) -> i32;
    fn select(count: i32, read: *mut u8, write: *mut u8, except: *mut u8, time: *mut u8) -> i32;
    fn setsockopt(fd: i32, level: i32, name: i32, value: *const c_void, len: u32) -> i32;
    fn pthread_sigmask(how: i32, set: *const u8, old: *mut u8) -> i32;
    fn sigaction(signal: i32, new: *const u8, old: *mut u8) -> i32;
    fn getpwuid_r(uid: u32, record: *mut u8, text: *mut u8, len: usize, found: *mut *mut u8) -> i32;
    fn getgrgid_r(gid: u32, record: *mut u8, text: *mut u8, len: usize, found: *mut *mut u8) -> i32;
    #[cfg_attr(all(target_os = "macos", target_arch = "x86_64"), link_name = "fstatat$INODE64")]
    fn fstatat(dir: i32, path: *const c_char, record: *mut u8, flags: i32) -> i32;
    #[cfg_attr(all(target_os = "macos", target_arch = "x86_64"), link_name = "statfs$INODE64")]
    fn statfs(path: *const c_char, record: *mut u8) -> i32;
    #[cfg_attr(all(target_os = "macos", target_arch = "x86_64"), link_name = "fstatfs$INODE64")]
    fn fstatfs(fd: i32, record: *mut u8) -> i32;
    #[cfg(not(target_os = "linux"))]
    #[cfg_attr(all(target_os = "macos", target_arch = "x86_64"), link_name = "getfsstat$INODE64")]
    fn getfsstat(records: *mut u8, size: Size, flags: i32) -> i32;
    fn msgget(key: Key, flags: i32) -> i32;
    fn msgctl(id: i32, command: i32, record: *mut u8) -> i32;
}
#[cfg(target_os = "linux")]
type Count = u64;
#[cfg(target_os = "freebsd")]
type Key = i64;
#[cfg(not(target_os = "freebsd"))]
type Key = i32;
#[cfg(not(target_os = "linux"))]
type Count = u32;
#[cfg(target_os = "macos")]
type Size = i32;
#[cfg(target_os = "freebsd")]
type Size = i64;

fn file() -> (std::fs::File, CString) {
    static NUMBER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let number = NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("bu-sys-guard-{}-{number}", std::process::id()));
    let mut file = std::fs::File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
    file.write_all(b"twelve bytes").unwrap();
    file.rewind().unwrap();
    (file, CString::new(path.into_os_string().into_encoded_bytes()).unwrap())
}

/// Calls that fill a buffer of the caller's length: a full one, a short one, and none.
#[test]
fn fill() {
    let (file, name) = file();
    let fd = file.as_raw_fd();
    for len in [0, 5, 12, 32] {
        let (got, _, written) = filled(len, |p| {
            (&file).rewind().unwrap();
            // SAFETY: [local] len bytes are at the pointer.
            unsafe { read(fd, p, len) }
        });
        assert_eq!((got as usize, written), (len.min(12), len.min(12)));
    }
    let link = CString::new([name.as_bytes(), b"-link"].concat()).unwrap();
    // SAFETY: [local] two terminated names.
    assert_eq!(unsafe { symlinkat(c"to/somewhere".as_ptr(), AT_FDCWD, link.as_ptr()) }, 0);
    for len in [1, 12, 40] {
        // SAFETY: [local] len bytes are at the pointer.
        let (got, bytes, written) = filled(len, |p| unsafe { readlinkat(AT_FDCWD, link.as_ptr(), p, len) });
        assert_eq!((got as usize, written), (len.min(12), len.min(12)));
        assert_eq!(bytes[..written], b"to/somewhere"[..written]);
    }
    // _CS_PATH is 1 on macOS and FreeBSD, and 0 in the C libraries of Linux.
    let path = i32::from(!LINUX);
    // SAFETY: [local] len bytes are at the pointer.
    let whole = filled(0, |p| unsafe { confstr(path, p, 0) }).0;
    for len in [1, 4, whole, whole + 9] {
        // SAFETY: [local] len bytes are at the pointer.
        let (got, bytes, _) = filled(len, |p| unsafe { confstr(path, p, len) });
        assert_eq!(got, whole);
        assert_eq!(bytes[len.min(whole) - 1], 0, "the text is cut, and ends in a NUL");
    }
    // SAFETY: [local] room for 1024 numbers.
    let (count, _, written) = filled(4096, |p| unsafe { getgroups(1024, p.cast()) });
    assert!(count >= 0 && written <= 4 * count as usize);
    if count > 1 {
        // SAFETY: [local] room for one number.
        assert_eq!(filled(4, |p| unsafe { getgroups(1, p.cast()) }).0, -1);
    }
    // SAFETY: [local] room for three numbers.
    let (count, _, written) = filled(24, |p| unsafe { getloadavg(p.cast(), 3) });
    assert!(count >= -1 && written <= 24);
    if let Ok(pair) = terminal_pair() {
        // SAFETY: [local] len bytes are at the pointer.
        let long = filled(256, |p| unsafe { ttyname_r(pair.1.as_raw_fd(), p, 256) });
        assert_eq!(long.0, 0);
        assert!(CStr::from_bytes_until_nul(&long.1).unwrap().to_bytes().starts_with(b"/dev/"));
        for len in [0, 1, 5] {
            // SAFETY: [local] len bytes are at the pointer.
            assert_ne!(filled(len, |p| unsafe { ttyname_r(pair.1.as_raw_fd(), p, len) }).0, 0);
        }
    }
    // SAFETY: [local] two terminated names.
    unsafe { assert_eq!((unlink(link.as_ptr()), unlink(name.as_ptr())), (0, 0)) };
}

/// Names that end where the readable memory ends, and a file's changes by them.
#[test]
fn names() {
    let (_file, name) = file();
    let other = CString::new([name.as_bytes(), b"-other"].concat()).unwrap();
    let (from, to) = (Edge::text(&name), Edge::text(&other));
    // SAFETY: [local] terminated names, and two times that end with their page.
    unsafe {
        assert_eq!(truncate(from.at(), 3), 0);
        assert_eq!(rename(from.at(), to.at()), 0);
        assert_eq!(utime(to.at(), Edge::of(&[7i64, 9]).at()), 0);
        let fd = openat(AT_FDCWD, to.at(), 0);
        assert!(fd >= 0);
        drop(OwnedFd::from_raw_fd(fd));
        assert_eq!(openat(AT_FDCWD, from.at(), 0), -1);
        assert_eq!(unlink(to.at()), 0);
    }
}

/// Bytes and records that end where the readable memory ends.
#[test]
fn input() {
    let (mut file, name) = file();
    let text = Edge::new(b"at the edge");
    // SAFETY: [local] each length is that of the bytes at the pointer.
    unsafe {
        assert_eq!(write(file.as_raw_fd(), text.at(), 11), 11);
        assert_eq!(write(file.as_raw_fd(), ptr::null(), 0), 0);
        let times = [7i64, 0, 9, 0];
        let times = Edge::of(&times);
        assert_eq!(futimens(file.as_raw_fd(), times.at()), 0);
        let (one, two) = std::os::unix::net::UnixDatagram::pair().unwrap();
        assert_eq!(send(one.as_raw_fd(), text.at(), 11, 0), 11);
        assert_eq!(two.recv(&mut [0; 32]).unwrap(), 11);
        let (level, buffer) = if LINUX { (1, 7) } else { (0xffff, 0x1001) };
        let size = Edge::of(&[8192i32]);
        assert_eq!(setsockopt(one.as_raw_fd(), level, buffer, size.at(), 4), 0);
        if LINUX {
            // SO_ATTACH_FILTER, whose record holds an address, refuses four bytes.
            assert_eq!(setsockopt(one.as_raw_fd(), 1, 26, size.at(), 4), -1);
        }
        let limit = filled(16, |p| getrlimit(0, p)).1;
        assert_eq!(setrlimit(0, Edge::new(&limit).at()), 0);
        assert_eq!(unlink(name.as_ptr()), 0);
    }
    file.rewind().unwrap();
    let mut now = String::new();
    file.read_to_string(&mut now).unwrap();
    assert_eq!(now, "at the edges");
}

/// An option whose value could hold an address does not reach the kernel.
#[test]
fn options() {
    let one = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let refused = |level, option, len: usize| {
        let result = bu_sys::socket::set_bytes(one.as_fd(), level, option, &vec![0; len]);
        result.is_err_and(|error| error.kind() == std::io::ErrorKind::InvalidInput && error.raw_os_error().is_none())
    };
    // SO_ATTACH_FILTER and SO_ATTACH_REUSEPORT_CBPF of Linux, and a number of nobody.
    for option in [26, 51, 9999] {
        assert!(refused(1, option, 16) && refused(1, option, 5) && !refused(1, option, 4));
    }
    bu_sys::socket::reset_on_close(one.as_fd()).unwrap();
}

/// One record that a call fills: its result, and how far it wrote.
#[track_caller]
fn whole(len: usize, call: impl Fn(*mut u8) -> i32) -> Vec<u8> {
    let (result, bytes, written) = filled(len, call);
    assert_eq!((result, written), (0, len), "the record is not {len} bytes long");
    bytes
}

/// The records of clocks, limits, usage, names of the system, files, and volumes.
#[test]
fn records() {
    let clock = if MACOS { 6 } else if LINUX { 1 } else { 4 };
    // SAFETY: [A1] each size is that of the record in the system's headers.
    unsafe {
        for clock in [0, clock] {
            assert_eq!(whole(16, |p| clock_gettime(clock, p)).len(), 16);
            whole(16, |p| clock_getres(clock, p));
        }
        assert_eq!(filled(16, |p| clock_gettime(9999, p)).0, -1);
        // The four bytes after the microseconds of macOS are padding.
        let (result, _, written) = filled(32, |p| getitimer(0, p));
        assert_eq!((result, written), (0, 32));
        for which in 0..8 {
            whole(16, |p| getrlimit(which, p));
        }
        assert_eq!(filled(16, |p| getrlimit(9999, p)).0, -1);
        // musl's header gives the record 16 words more than any kernel fills.
        let usage = if cfg!(target_env = "musl") { 272 } else { 144 };
        let (result, _, written) = filled(usage, |p| getrusage(0, p));
        assert_eq!((result, written), (0, 144));
        let (id, _, written) = filled(usage, |p| {
            #[allow(clippy::zombie_processes)] // wait4 is what takes it
            let child = std::process::Command::new("true").spawn().unwrap();
            wait4(child.id() as i32, ptr::null_mut(), 0, p)
        });
        assert!(id > 0 && written == 144);
        let names = if LINUX { 6 * 65 } else { 5 * 256 };
        let (result, bytes, written) = filled(names, |p| uname(p));
        assert!(result >= 0 && written <= names);
        assert!(CStr::from_bytes_until_nul(&bytes).unwrap().count_bytes() > 0);
    }
    let (file, name) = file();
    let (status, volume) = if MACOS {
        (144, 2168)
    } else if !LINUX {
        (224, 2344)
    } else {
        (if cfg!(target_arch = "aarch64") { 128 } else { 144 }, 120)
    };
    let edge = Edge::text(&name);
    // SAFETY: [A1] each size is that of the record in the system's headers.
    unsafe {
        let (result, _, written) = filled(status, |p| fstatat(AT_FDCWD, edge.at(), p, 0));
        assert!(result == 0 && written <= status);
        let (result, _, written) = filled(volume, |p| statfs(edge.at(), p));
        assert!(result == 0 && written <= volume);
        let (result, _, written) = filled(volume, |p| fstatfs(file.as_raw_fd(), p));
        assert!(result == 0 && written <= volume);
        assert_eq!(unlink(name.as_ptr()), 0);
        assert_eq!(filled(status, |p| fstatat(AT_FDCWD, edge.at(), p, 0)).0, -1);
        assert_eq!(filled(volume, |p| statfs(edge.at(), p)).0, -1);
    }
}

/// The records of terminals, polls, sets of descriptors, and signals.
#[test]
fn waits() {
    let (one, two) = std::os::unix::net::UnixStream::pair().unwrap();
    (&one).write_all(b"x").unwrap();
    let fd = two.as_raw_fd();
    let pollfd = [fd.to_ne_bytes(), [1, 0, 0, 0]].concat();
    // SAFETY: [A1] each size is that of the record in the system's headers.
    unsafe {
        let (result, bytes, written) = filled(8, |p| {
            ptr::copy_nonoverlapping(pollfd.as_ptr(), p, 8);
            poll(p, 1, 0)
        });
        assert_eq!((result, written, bytes[6]), (1, 8, 1));
        assert!(fd < 1024);
        let (result, bytes, _) = filled(128, |p| {
            ptr::write_bytes(p, 0, 128);
            *p.add(fd as usize / 8) = 1 << (fd % 8);
            select(fd + 1, p, ptr::null_mut(), ptr::null_mut(), [0i64; 2].as_mut_ptr().cast())
        });
        assert_eq!((result, bytes[fd as usize / 8]), (1, 1 << (fd % 8)));
        // Linux writes the time that is left. The two numbers end with their buffer.
        let left = filled(16, |p| {
            p.cast::<[i64; 2]>().write([0, 1000]);
            select(0, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), p)
        });
        assert_eq!(left.0, 0);
        let set = if LINUX { 128 } else if MACOS { 4 } else { 16 };
        let (result, _, written) = filled(set, |p| pthread_sigmask(1, ptr::null(), p));
        assert!(result == 0 && written <= set);
        let action = if LINUX { 152 } else if MACOS { 16 } else { 32 };
        for signal in [1, 2, 15] {
            let (result, _, written) = filled(action, |p| sigaction(signal, ptr::null(), p));
            assert!(result == 0 && written <= action);
        }
        assert_eq!(filled(action, |p| sigaction(9999, ptr::null(), p)).0, -1);
        if let Ok(pair) = terminal_pair() {
            let termios = if LINUX { 60 } else if MACOS { 72 } else { 44 };
            let (result, _, written) = filled(termios, |p| tcgetattr(pair.1.as_raw_fd(), p));
            assert!(result == 0 && written <= termios);
        }
        assert_eq!(filled(60, |p| tcgetattr(fd, p)).0, -1);
    }
}

/// Accounts: the strings lie in the caller's buffer, and one that is too short is refused.
#[test]
fn accounts() {
    let sizes = if LINUX { [48, 32] } else if MACOS { [72, 32] } else { [80, 32] };
    for (is_group, size) in [false, true].into_iter().zip(sizes) {
        for len in [0, 1, 9, 4096] {
            let mut found = ptr::null_mut();
            let slot = &raw mut found;
            filled(size, |record| {
                // SAFETY: [A1] the record's size is that of the headers, and len bytes follow.
                let (result, _, _) = filled(len, |text| unsafe {
                    let lookup = if is_group { getgrgid_r } else { getpwuid_r };
                    let result = lookup(0, record, text, len, slot);
                    if result == 0 && !(*slot).is_null() {
                        let ends = |at: *const u8| {
                            let left = (text as usize + len).checked_sub(at as usize);
                            let left = left.filter(|left| (1..=len).contains(left)).unwrap();
                            assert!((0..left).any(|n| at.add(n).read() == 0));
                        };
                        ends(record.cast::<*const u8>().read());
                        // The members of a group: pointers that end in a null one.
                        let mut next = record.cast::<*const [*const u8; 1]>().add(3 * usize::from(is_group)).read();
                        while is_group && !next.is_null() {
                            assert!((text as usize..=text as usize + len - 8).contains(&(next as usize)));
                            let [member] = next.read_unaligned();
                            if member.is_null() {
                                break;
                            }
                            ends(member);
                            next = next.add(1);
                        }
                    }
                    result
                });
                assert_eq!(result == 0, len == 4096, "{len} bytes: {result}");
            });
        }
    }
}

/// The list of mounted volumes: whole records, as many as there is room for.
#[cfg(not(target_os = "linux"))]
#[test]
fn volumes() {
    let record = if MACOS { 2168 } else { 2344 };
    let nowait = 2;
    // SAFETY: [A1] each size is that of the buffer.
    unsafe {
        let all = getfsstat(ptr::null_mut(), 0, nowait) as usize;
        assert!(all > 1);
        for len in [record - 1, record, 2 * record - 1, all * record, (all + 2) * record] {
            let (found, _, written) = filled(len, |p| getfsstat(p, len as Size, nowait));
            let room = (len / record).min(all);
            assert!(found as usize == room && written <= room * record, "{len}: {found} {written}");
            assert!(room == 0 || written > (room - 1) * record);
        }
    }
}

/// mincore writes a byte for each page of the range, and no more.
#[test]
fn residency() {
    let page = page();
    let pages = Edge::new(&vec![1; 5 * page]);
    for len in [1, page, page + 1, 5 * page] {
        let count = len.div_ceil(page);
        // SAFETY: [local] a byte for each page of the range, which is mapped.
        let (result, _, written) = filled(count, |p| unsafe { mincore(pages.at::<u8>().cast_mut(), len, p) });
        assert_eq!((result, written), (0, count));
    }
}

/// The record of a message queue.
#[test]
fn queues() {
    let len = if LINUX { 120 } else if MACOS { 116 } else { 120 };
    // SAFETY: [A1] the size is that of msqid_ds in the system's headers.
    unsafe {
        let id = msgget(0, 0o1600);
        if id < 0 {
            return; // This place has no System V queues, or has them all in use.
        }
        let (result, _, written) = filled(len, |p| msgctl(id, 2, p));
        assert!(result == 0 && written <= len, "{written}");
        assert_eq!(msgctl(id, 0, ptr::null_mut()), 0);
        assert_eq!(filled(len, |p| msgctl(id, 2, p)).0, -1);
    }
}

/// select(2) of Linux writes the time that is left into the time that it was given.
#[test]
fn urgent_data() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut sender = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (receiver, _) = listener.accept().unwrap();
    assert!(!bu_sys::socket::ahead_of_urgent(receiver.as_fd()).unwrap());
    sender.write_all(b"text").unwrap();
    bu_sys::socket::send_urgent(sender.as_fd(), b"!").unwrap();
    // The urgent byte may arrive after the text.
    while !bu_sys::socket::ahead_of_urgent(receiver.as_fd()).unwrap() {
        std::thread::yield_now();
    }
}

/// The calls that only Linux has, by their numbers and by the C library.
#[cfg(target_os = "linux")]
#[test]
fn linux() {
    // SAFETY: [A1] each line has the types that the system's headers give the function.
    unsafe extern "C" {
        fn syscall(number: i64, ...) -> i64;
        fn prctl(operation: i32, ...) -> i32;
        fn getresuid(real: *mut u32, effective: *mut u32, saved: *mut u32) -> i32;
        fn adjtimex(record: *mut u8) -> i32;
        fn openpty(main: *mut i32, other: *mut i32, name: *mut u8, record: *const u8, size: *const u8) -> i32;
        fn fsetxattr(fd: i32, name: *const c_char, value: *const u8, len: usize, flags: i32) -> i32;
        fn fgetxattr(fd: i32, name: *const c_char, value: *mut u8, len: usize) -> isize;
        fn flistxattr(fd: i32, names: *mut u8, len: usize) -> isize;
        fn statvfs(path: *const c_char, record: *mut u8) -> i32;
    }
    #[cfg(target_arch = "aarch64")]
    let [sched_get, sched_attr, capget, statx, random] = [123, 275, 90, 291, 278];
    #[cfg(target_arch = "x86_64")]
    let [sched_get, sched_attr, capget, statx, random] = [204, 315, 125, 332, 318];
    let (file, name) = file();
    let fd = file.as_raw_fd();
    // SAFETY: [A1] each size is that of the record in the system's headers, or is given with it.
    unsafe {
        let (got, _, written) = filled(128, |p| syscall(sched_get, 0, 128usize, p));
        assert!(got > 0 && got as usize == written, "{got} {written}");
        assert_eq!(filled(1, |p| syscall(sched_get, 0, 1usize, p)).0, -1);
        for len in [48, 56] {
            let (got, bytes, written) = filled(len, |p| syscall(sched_attr, 0, p, len, 0));
            assert!(got == 0 && written <= len && bytes[0] as usize <= len);
        }
        assert_eq!(filled(47, |p| syscall(sched_attr, 0, p, 47usize, 0)).0, -1);
        let header = Edge::of(&[0x2008_0522u32, 0]);
        let (got, _, written) = filled(24, |p| syscall(capget, header.at::<u8>(), p));
        assert_eq!((got, written), (0, 24));
        let (got, _, written) = filled(256, |p| syscall(statx, -100, name.as_ptr(), 0, 0x7ff, p));
        assert!(got == 0 && written <= 256);
        for len in [0, 1, 33] {
            assert_eq!(filled(len, |p| syscall(random, p, len, 0)).0 as usize, len);
        }
        let (got, bytes, written) = filled(16, |p| prctl(16, p));
        assert!(got == 0 && written <= 16 && bytes.contains(&0));
        let (got, _, written) = filled(12, |p| getresuid(p.cast(), p.add(4).cast(), p.add(8).cast()));
        assert_eq!((got, written), (0, 12));
        let (got, _, written) = filled(208, |p| {
            ptr::write_bytes(p, 0, 208);
            adjtimex(p)
        });
        assert!(got >= 0 && written <= 208);
        let (got, _, written) = filled(112, |p| statvfs(name.as_ptr(), p));
        assert!(got == 0 && written <= 112);
        let (got, _, written) = filled(8, |p| openpty(p.cast(), p.add(4).cast(), ptr::null_mut(), ptr::null(), ptr::null()));
        assert!(got == 0 && written <= 8);
        let value = Edge::new(b"value");
        if fsetxattr(fd, c"user.guard".as_ptr(), value.at(), 5, 0) == 0 {
            let (got, _, written) = filled(9, |p| fgetxattr(fd, c"user.guard".as_ptr(), p, 9));
            assert_eq!((got, written), (5, 5));
            assert_eq!(filled(4, |p| fgetxattr(fd, c"user.guard".as_ptr(), p, 4)).0, -1);
            assert_eq!(filled(0, |p| fgetxattr(fd, c"user.guard".as_ptr(), p, 0)).0, 5);
            assert_eq!(filled(64, |p| flistxattr(fd, p, 64)).0, 11);
            assert_eq!(filled(10, |p| flistxattr(fd, p, 10)).0, -1);
        }
        assert_eq!(unlink(name.as_ptr()), 0);
    }
}

/// The calls that only macOS has.
#[cfg(target_os = "macos")]
#[test]
fn macos() {
    // SAFETY: [A1] each line has the types that the system's headers give the function.
    unsafe extern "C" {
        fn proc_listallpids(pids: *mut u8, len: i32) -> i32;
        fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, record: *mut u8, len: i32) -> i32;
        fn proc_pidpath(pid: i32, path: *mut u8, len: u32) -> i32;
        fn sysctlbyname(name: *const c_char, old: *mut u8, len: *mut usize, new: *const u8, size: usize) -> i32;
        fn fsetxattr(fd: i32, name: *const c_char, value: *const u8, len: usize, at: u32, options: i32) -> i32;
        fn fgetxattr(fd: i32, name: *const c_char, value: *mut u8, len: usize, at: u32, options: i32) -> isize;
        fn flistxattr(fd: i32, names: *mut u8, len: usize, options: i32) -> isize;
        fn if_nametoindex(name: *const c_char) -> u32;
        fn if_indextoname(index: u32, name: *mut u8) -> *mut u8;
        fn getdomainname(name: *mut u8, len: i32) -> i32;
        fn mach_timebase_info(ratio: *mut u8) -> i32;
        fn kqueue() -> i32;
        fn kevent(queue: i32, new: *const u8, count: i32, events: *mut u8, room: i32, wait: *const [i64; 2]) -> i32;
        fn statvfs(path: *const c_char, record: *mut u8) -> i32;
    }
    let (file, name) = file();
    let (fd, me) = (file.as_raw_fd(), std::process::id() as i32);
    // SAFETY: [A1] each size is that of the record in the system's headers, or is given with it.
    unsafe {
        for len in [4, 4096, 1 << 16] {
            let (_, _, written) = filled(len, |p| proc_listallpids(p, len as i32));
            assert!(written <= len);
        }
        // PROC_PIDTBSDINFO, PROC_PIDTASKINFO, and PROC_PIDVNODEPATHINFO.
        for (flavor, size) in [(3, 136), (4, 96), (9, 2352)] {
            let (got, _, written) = filled(size, |p| proc_pidinfo(me, flavor, 0, p, size as i32));
            assert!(got as usize == size && written <= size);
            assert_eq!(filled(size - 1, |p| proc_pidinfo(me, flavor, 0, p, size as i32 - 1)).0, 0);
        }
        let (got, _, written) = filled(4096, |p| proc_pidpath(me, p, 4096));
        assert!(got > 0 && written > got as usize, "the text has {got} bytes, and {written} were written");
        let mut len = 0;
        assert_eq!(sysctlbyname(c"kern.osrelease".as_ptr(), ptr::null_mut(), &mut len, ptr::null(), 0), 0);
        for room in [1, len - 1, len, len + 5] {
            let (got, _, written) = filled(room, |p| {
                let mut size = room;
                let got = sysctlbyname(c"kern.osrelease".as_ptr(), p, &mut size, ptr::null(), 0);
                assert!(got != 0 || size == len);
                got
            });
            assert_eq!(got == 0, room >= len);
            assert!(written <= len);
        }
        let value = Edge::new(b"value");
        assert_eq!(fsetxattr(fd, c"user.guard".as_ptr(), value.at(), 5, 0, 0), 0);
        let (got, _, written) = filled(9, |p| fgetxattr(fd, c"user.guard".as_ptr(), p, 9, 0, 0));
        assert_eq!((got, written), (5, 5));
        assert_eq!(filled(4, |p| fgetxattr(fd, c"user.guard".as_ptr(), p, 4, 0, 0)).0, -1);
        assert!(filled(256, |p| flistxattr(fd, p, 256, 0)).0 >= 11);
        assert_eq!(filled(1, |p| flistxattr(fd, p, 1, 0)).0, -1);
        let index = if_nametoindex(Edge::text(c"lo0").at());
        let (got, bytes, written) = filled(16, |p| !if_indextoname(index, p).is_null());
        assert!(got && written <= 16 && bytes.starts_with(b"lo0\0"));
        assert!(filled(256, |p| getdomainname(p, 256)).2 <= 256);
        whole(8, |p| mach_timebase_info(p));
        let (got, _, written) = filled(64, |p| statvfs(name.as_ptr(), p));
        assert!(got == 0 && written <= 64);
        let queue = OwnedFd::from_raw_fd(kqueue());
        let mut event = [0u8; 32];
        event[..8].copy_from_slice(&(fd as u64).to_ne_bytes());
        event[8..12].copy_from_slice(&[0xff, 0xff, 1, 0]); // EVFILT_READ, EV_ADD
        let new = Edge::new(&event);
        let (got, _, written) = filled(32, |p| kevent(queue.as_raw_fd(), new.at(), 1, p, 1, &[0; 2]));
        assert_eq!((got, written), (1, 32));
        assert_eq!(unlink(name.as_ptr()), 0);
    }
}
