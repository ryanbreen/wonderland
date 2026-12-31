//! Lines of a computer, such as /dev/ttyS0: how they are opened and set, their break, and the
//! signals of a modem. The requests are those of ioctl_tty(2), and of tty(4) on macOS and
//! FreeBSD, which have other numbers for them and other bits in the control modes.
use crate::terminal::{iflag, Termios};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};

/// The bits of the control modes.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub mod flag {
    pub const WORD_SIZE: u32 = 0x30;
    pub const SEVEN: u32 = 0x20;
    pub const EIGHT: u32 = 0x30;
    pub const TWO_STOPS: u32 = 0x40;
    pub const READ: u32 = 0x80;
    pub const PARITY: u32 = 0x100;
    pub const ODD: u32 = 0x200;
    pub const LOCAL: u32 = 0x800;
    pub const HARD_FLOW: u32 = 0x8000_0000;
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub mod flag {
    pub const WORD_SIZE: u32 = 0x300;
    pub const SEVEN: u32 = 0x200;
    pub const EIGHT: u32 = 0x300;
    pub const TWO_STOPS: u32 = 0x400;
    pub const READ: u32 = 0x800;
    pub const PARITY: u32 = 0x1000;
    pub const ODD: u32 = 0x2000;
    pub const LOCAL: u32 = 0x8000;
    pub const HARD_FLOW: u32 = 0x3_0000;
}

/// IXOFF, by which a line stops and starts what it gets.
pub const STOPS_INPUT: u32 = if cfg!(any(target_os = "linux", target_os = "breenix")) { 0x1000 } else { 0x400 };
/// BRKINT and IGNPAR.
pub const BREAK_INTERRUPTS: u32 = 2;
pub const NO_BAD_PARITY: u32 = 4;
/// ISTRIP and IXON.
pub const SEVEN_BITS: u32 = 0x20;
pub const STOPS_OUTPUT: u32 = iflag::IXON;

/// The signals of a modem, for `signals`.
pub const DTR: u32 = 2;
pub const RTS: u32 = 4;
pub const CTS: u32 = 0x20;
pub const CARRIER: u32 = 0x40;
pub const RING: u32 = 0x80;
pub const DSR: u32 = 0x100;

/// The rates that termios(3) has for a line.
const RATES: [(u32, u32); 30] = [
    (50, 1), (75, 2), (110, 3), (134, 4), (150, 5), (200, 6), (300, 7), (600, 8), (1200, 9),
    (1800, 10), (2400, 11), (4800, 12), (9600, 13), (19200, 14), (38400, 15), (57600, 0x1001),
    (115_200, 0x1002), (230_400, 0x1003), (460_800, 0x1004), (500_000, 0x1005), (576_000, 0x1006),
    (921_600, 0x1007), (1_000_000, 0x1008), (1_152_000, 0x1009), (1_500_000, 0x100a),
    (2_000_000, 0x100b), (2_500_000, 0x100c), (3_000_000, 0x100d), (3_500_000, 0x100e),
    (4_000_000, 0x100f),
];

/// Set the rate of a line in both directions. The answer is whether there is such a rate.
pub fn set_rate(modes: &mut Termios, rate: u32) -> bool {
    let Some(&(_, bits)) = RATES.iter().find(|(known, _)| *known == rate) else {
        return false;
    };
    if cfg!(any(target_os = "linux", target_os = "breenix")) {
        // The upper half has a rate of its own for the input, if it is another one.
        modes.c_cflag = modes.c_cflag & !(0x100f | 0x100f << 16) | bits;
    } else {
        (modes.c_ispeed, modes.c_ospeed) = (rate, rate);
    }
    true
}

mod request {
    const BSD: bool = cfg!(not(any(target_os = "linux", target_os = "breenix")));
    pub const EXCLUSIVE: u32 = if BSD { 0x2000_740d } else { 0x540c };
    pub const SIGNALS: u32 = if BSD { 0x4004_746a } else { 0x5415 };
    pub const WAITING: u32 = if BSD { 0x4004_7473 } else { 0x5411 };
    pub const BREAK: u32 = if BSD { 0x2000_747b } else { 0x5427 };
    pub const NO_BREAK: u32 = if BSD { 0x2000_747a } else { 0x5428 };
}

fn ask(line: BorrowedFd<'_>, request: u32, answer: &mut u32) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    // SAFETY: each request above takes nothing, or writes one number of 32 bits, and there is
    // room for that.
    unsafe {
        crate::calls::ioctl(line, request as usize, std::ptr::from_mut(answer) as usize)?;
    }
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    {
        // SAFETY: the signature is that of ioctl(2).
        unsafe extern "C" {
            fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
        }
        // SAFETY: as above.
        if unsafe { ioctl(line.as_raw_fd(), request.into(), std::ptr::from_mut(answer)) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let _ = line.as_raw_fd();
    Ok(())
}

/// Open a line, which is for nobody else then, without waiting for a carrier. It does not become
/// the terminal of this process, and reads and writes do not wait.
pub fn open(path: &std::path::Path) -> io::Result<File> {
    use std::os::fd::AsFd;
    use std::os::unix::fs::OpenOptionsExt;
    let flags = crate::terminal::O_NOCTTY | crate::OpenFlags::NONBLOCK as i32;
    let line = File::options().read(true).write(true).custom_flags(flags).open(path)?;
    crate::terminal_attributes(line.as_fd())?;
    // What cannot be had alone is still a line.
    let _ = ask(line.as_fd(), request::EXCLUSIVE, &mut 0);
    Ok(line)
}

/// Throw away what was written to a line and is not sent yet.
pub fn discard_output(line: BorrowedFd<'_>) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    {
        /// TCFLSH and TCOFLUSH, ioctl_tty(2).
        const DISCARD: (usize, usize) = (0x540b, 1);
        // SAFETY: this request takes a number, and writes nothing.
        unsafe { crate::calls::ioctl(line, DISCARD.0, DISCARD.1) }.map(drop)
    }
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    {
        // TCOFLUSH, tcflush(3).
        match crate::numbers::tcflush(line.as_raw_fd(), 2) {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

/// How many bytes were written to a line and are not sent yet.
pub fn waiting_output(line: BorrowedFd<'_>) -> io::Result<u32> {
    let mut count = 0;
    ask(line, request::WAITING, &mut count)?;
    Ok(count)
}

/// Begin or end the break of a line, on which no data goes meanwhile. The beginning can wait
/// until what was written before is sent.
pub fn set_break(line: BorrowedFd<'_>, on: bool) -> io::Result<()> {
    ask(line, if on { request::BREAK } else { request::NO_BREAK }, &mut 0)
}

/// The signals of the modem at a line, if it has any.
pub fn signals(line: BorrowedFd<'_>) -> io::Result<u32> {
    let mut signals = 0;
    ask(line, request::SIGNALS, &mut signals)?;
    Ok(signals)
}
