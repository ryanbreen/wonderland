//! What the clocks that a time server reads need: memory that another program
//! shares, a device that notes pulses, and the line of a serial port.
use crate::calls::ioctl;
use crate::sysinfo::{ipc_ctl, ipc_shared, Ipc, Query};
use std::{
    fs::File,
    io,
    os::fd::{AsFd, BorrowedFd},
};

mod shared {
    use std::io;
    #[cfg(target_os = "breenix")]
    use libbreenix::syscall::{nr, raw::syscall3};

    #[cfg(not(target_os = "breenix"))]
    extern "C" {
        fn shmat(id: i32, address: *const u32, flags: i32) -> *mut u32;
        fn shmdt(address: *const u32) -> i32;
    }

    pub fn attach(id: i32) -> io::Result<*mut u32> {
        #[cfg(not(target_os = "breenix"))]
        // SAFETY: with no address of the caller's, the kernel takes a place that is free.
        let at = unsafe { shmat(id, std::ptr::null(), 0) } as isize;
        #[cfg(not(target_os = "breenix"))]
        if at == -1 {
            return Err(io::Error::last_os_error());
        }
        #[cfg(target_os = "breenix")]
        // SAFETY: the same.
        let at = unsafe { syscall3(nr::SHMAT, id as u64, 0, 0) } as i64;
        #[cfg(target_os = "breenix")]
        if (-4095..0).contains(&at) {
            return Err(io::Error::from_raw_os_error(-at as i32));
        }
        Ok(at as *mut u32)
    }
    pub fn detach(at: *mut u32) {
        #[cfg(not(target_os = "breenix"))]
        // SAFETY: the address is one that attach gave, and its one owner goes with it.
        unsafe {
            shmdt(at)
        };
        #[cfg(target_os = "breenix")]
        // SAFETY: the same.
        unsafe {
            syscall3(nr::SHMDT, at as u64, 0, 0)
        };
    }
}

/// A segment of shared memory (shmget(2)) that other programs write at any
/// time, so it is read and written a word at a time and never borrowed.
pub struct Segment {
    at: *mut u32,
    words: usize,
}
// SAFETY: the address holds in every thread, and each access is a volatile one of a word.
unsafe impl Send for Segment {}

impl Segment {
    /// The segment with this key, which is made when there is none. One that
    /// others could write although `mode` keeps them out is refused.
    pub fn attach(key: u32, bytes: usize, mode: u32) -> io::Result<Self> {
        let id = ipc_shared(i64::from(key), bytes as u64, mode)?;
        // macOS does not tell whose it is.
        if let Ok((_, record)) = ipc_ctl(Ipc::Memory, id, Query::ById) {
            // struct ipc64_perm: the key, uid, gid, cuid, cgid, and mode.
            let [_, uid, _, cuid, _, own] = std::array::from_fn(|n| (record[n / 2] >> (n % 2 * 32)) as u32);
            let me = crate::user_ids().1;
            let good = |id: u32| id == 0 || id == me;
            if mode & 0o022 == 0 && (own & 0o022 != 0 || !good(uid) || !good(cuid)) {
                return Err(io::Error::other("the shared memory with its key is another user's"));
            }
        }
        Ok(Self { at: shared::attach(id)?, words: bytes / 4 })
    }
    pub fn get(&self, word: usize) -> u32 {
        assert!(word < self.words);
        // SAFETY: the word is in the segment, which is attached and aligned to a page.
        unsafe { self.at.add(word).read_volatile() }
    }
    pub fn set(&self, word: usize, value: u32) {
        assert!(word < self.words);
        // SAFETY: the same, and no reference to it exists.
        unsafe { self.at.add(word).write_volatile(value) }
    }
    /// The word after an access of others is seen after those before it.
    pub fn fence(&self) {
        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    }
}
impl Drop for Segment {
    fn drop(&mut self) {
        shared::detach(self.at);
    }
}

/// A device that notes when a pulse begins or ends: the kernel's
/// Documentation/driver-api/pps.rst, and RFC 2783. The numbers and the places
/// in the records are what a C program of ours printed on Linux.
pub struct Pulses {
    file: File,
    falling: bool,
}
const PPS_GETPARAMS: usize = 0x8008_70a1;
const PPS_SETPARAMS: usize = 0x4008_70a2;
const PPS_GETCAP: usize = 0x8008_70a3;
const PPS_FETCH: usize = 0xc008_70a4;

impl Pulses {
    /// Note the edge that rises, or the one that falls.
    pub fn open(path: &std::path::Path, falling: bool) -> io::Result<Self> {
        let file = File::options().read(true).write(true).open(path)?;
        if !cfg!(target_os = "linux") {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "this system has no devices for pulses"));
        }
        let edge = if falling { 2 } else { 1 };
        let mut can = 0u32;
        let mut settings = [0u32; 10];
        // SAFETY: the request writes one int.
        unsafe { ioctl(file.as_fd(), PPS_GETCAP, &mut can as *mut u32 as usize) }?;
        if can & edge == 0 {
            return Err(io::Error::other("the device does not note that edge of the pulse"));
        }
        // SAFETY: the request writes a record of 40 bytes, as large as this one.
        unsafe { ioctl(file.as_fd(), PPS_GETPARAMS, settings.as_mut_ptr() as usize) }?;
        if settings[1] & edge == 0 {
            // The first version of the interface, and times in seconds and nanoseconds.
            (settings[0], settings[1]) = (1, settings[1] | edge | 0x1000);
            // SAFETY: the request reads the same record.
            unsafe { ioctl(file.as_fd(), PPS_SETPARAMS, settings.as_ptr() as usize) }?;
        }
        Ok(Self { file, falling })
    }
    /// The number of the last pulse and its time since 1970, in seconds and
    /// nanoseconds. Nothing before the first one.
    pub fn last(&self) -> io::Result<Option<(u32, i64, u32)>> {
        // The pulse in 48 bytes, and then for how long to wait: not at all.
        let mut record = [0u64; 8];
        // SAFETY: the request reads and writes a record of 64 bytes, as large as this one.
        unsafe { ioctl(self.file.as_fd(), PPS_FETCH, record.as_mut_ptr() as usize) }?;
        let edge = usize::from(self.falling);
        let number = (record[0] >> (edge * 32)) as u32;
        let (seconds, rest) = (record[1 + 2 * edge], record[2 + 2 * edge]);
        Ok((number != 0).then_some((number, seconds as i64, rest as u32)))
    }
}

/// How the characters of a serial line are sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SerialLine {
    pub baud: u32,
    /// Seven bits, or eight.
    pub seven: bool,
    /// Whether the parity is odd, if there is one.
    pub parity: Option<bool>,
    pub two_stops: bool,
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod line {
    pub const CSIZE: u32 = 0x30;
    pub const CS7: u32 = 0x20;
    pub const PARENB: u32 = 0x100;
    pub const PARODD: u32 = 0x200;
    pub const CSTOPB: u32 = 0x40;
    pub const CREAD: u32 = 0x80;
    pub const CLOCAL: u32 = 0x800;
    pub const TIOCMBIS: usize = 0x5416;
    pub const TIOCMBIC: usize = 0x5417;
    /// Each rate has the number of its place, and those from 16 up a bit of their own.
    const RATES: [u32; 32] = [
        0, 50, 75, 110, 134, 150, 200, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200, 38400, 0,
        57600, 115200, 230400, 460800, 500000, 576000, 921600, 1000000, 1152000, 1500000, 2000000,
        2500000, 3000000, 3500000, 4000000,
    ];
    pub fn speed(t: &mut crate::terminal::Termios, rate: u32) -> bool {
        let Some(at) = RATES.iter().position(|own| *own == rate && rate != 0) else { return false };
        let code = if at < 16 { at as u32 } else { 0x1000 | (at as u32 - 16) };
        t.c_cflag = t.c_cflag & !(0x100f | 0x100f << 16) | code;
        true
    }
}
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
mod line {
    pub const CSIZE: u32 = 0x300;
    pub const CS7: u32 = 0x200;
    pub const PARENB: u32 = 0x1000;
    pub const PARODD: u32 = 0x2000;
    pub const CSTOPB: u32 = 0x400;
    pub const CREAD: u32 = 0x800;
    pub const CLOCAL: u32 = 0x8000;
    pub const TIOCMBIS: usize = 0x8004_746c;
    pub const TIOCMBIC: usize = 0x8004_746b;
    pub fn speed(t: &mut crate::terminal::Termios, rate: u32) -> bool {
        (t.c_ispeed, t.c_ospeed) = (rate, rate);
        rate != 0
    }
}

/// Open a serial port that gives each byte as it comes and does not take the
/// place of the controlling terminal.
pub fn serial_port(path: &std::path::Path, how: SerialLine) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    // Without O_NONBLOCK, a port with no carrier would keep the caller here.
    let flags = crate::terminal::O_NOCTTY | crate::OpenFlags::NONBLOCK as i32;
    let port = File::options().read(true).write(true).custom_flags(flags).open(path)?;
    let mut t = crate::terminal_attributes(port.as_fd())?;
    crate::screen::raw(&mut t)?;
    t.c_cflag &= !(line::CSIZE | line::PARENB | line::PARODD | line::CSTOPB);
    // CS8 has all the bits of CSIZE.
    t.c_cflag |= line::CREAD | line::CLOCAL | if how.seven { line::CS7 } else { line::CSIZE };
    t.c_cflag |= how.parity.map_or(0, |odd| line::PARENB | if odd { line::PARODD } else { 0 });
    t.c_cflag |= if how.two_stops { line::CSTOPB } else { 0 };
    if !line::speed(&mut t, how.baud) {
        return Err(io::Error::other(format!("no line runs at {} baud", how.baud)));
    }
    crate::set_terminal_attributes(port.as_fd(), crate::terminal::TCSANOW, &t)?;
    Ok(port)
}

/// Raise or lower "data terminal ready" and "request to send" (ioctl_tty(2)).
/// A line that has neither answers with an error.
pub fn modem_lines(port: BorrowedFd<'_>, terminal: Option<bool>, request: Option<bool>) -> io::Result<()> {
    for (line, state) in [(2i32, terminal), (4, request)] {
        let Some(on) = state else { continue };
        let what = if on { line::TIOCMBIS } else { line::TIOCMBIC };
        // SAFETY: both requests read one int.
        unsafe { ioctl(port, what, &line as *const i32 as usize) }?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_programs_share_a_segment() {
        let key = 0x5754_0000 | std::process::id() & 0xffff;
        let one = Segment::attach(key, 96, 0o600).unwrap();
        let two = Segment::attach(key, 96, 0o600).unwrap();
        one.set(23, 7);
        assert_eq!((two.get(23), two.get(0)), (7, 0));
        let id = crate::sysinfo::ipc_find(Ipc::Memory, i64::from(key)).unwrap();
        drop((one, two));
        ipc_ctl(Ipc::Memory, id, Query::Remove).unwrap();
        // Where the kernel tells of its mode, one that all may write is not taken for a private one.
        drop(Segment::attach(key, 96, 0o666).unwrap());
        let id = crate::sysinfo::ipc_find(Ipc::Memory, i64::from(key)).unwrap();
        let told = ipc_ctl(Ipc::Memory, id, Query::ById).is_ok();
        assert_eq!(Segment::attach(key, 96, 0o600).is_err(), told);
        ipc_ctl(Ipc::Memory, id, Query::Remove).unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_serial_port_gives_bytes_as_they_come() {
        use std::{io::{Read, Write}, os::fd::AsRawFd};
        let (mut master, slave) = crate::process::terminal_pair().unwrap();
        let name = crate::identity::session::terminal_name(slave.as_raw_fd()).unwrap();
        let path = std::path::Path::new("/dev").join(name);
        let how = SerialLine { baud: 4800, seven: false, parity: None, two_stops: false };
        let mut port = serial_port(&path, how).unwrap();
        assert_eq!(port.read(&mut [0; 9]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        master.write_all(b"\x03\r\x00").unwrap();
        let mut bytes = [0; 9];
        let count = port.read(&mut bytes).unwrap();
        assert_eq!(&bytes[..count], b"\x03\r\x00");
        assert!(serial_port(&path, SerialLine { baud: 0, ..how }).is_err());
        assert!(serial_port(std::path::Path::new("/dev/null"), how).is_err());
        assert!(Pulses::open(std::path::Path::new("/dev/null"), false).is_err());
    }
}
