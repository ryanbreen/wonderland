//! The terminal, and what the user types there.
use crate::{keys::Keys, session::Mode};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP, SIGWINCH, SIG_IGN},
    terminal::{cc, iflag, lflag, oflag, TCSANOW},
    Termios,
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsFd, BorrowedFd},
};

const BSD: bool = cfg!(any(target_os = "macos", target_os = "freebsd"));
// The other flags of termios(3) have no names in bu-sys.
const IXOFF: u32 = if BSD { 0x400 } else { 0x1000 };
const IXANY: u32 = 0x800;
const TABS: u32 = if BSD { 4 } else { 0x1800 };
const ECHOCTL: u32 = if BSD { 0x40 } else { 0x200 };

fn put(flags: &mut u32, bits: u32, on: bool) {
    *flags = if on { *flags | bits } else { *flags & !bits };
}

/// The terminal of the user, changed for a mode.
pub fn settings(old: &Termios, mode: Mode, keys: &Keys) -> Termios {
    let mut new = *old;
    keys.apply(&mut new);
    put(&mut new.c_iflag, iflag::IXON | IXOFF, mode.flow);
    put(&mut new.c_iflag, IXANY, mode.flow && mode.any);
    put(&mut new.c_iflag, iflag::ICRNL, mode.edit);
    put(&mut new.c_oflag, oflag::OPOST, !mode.plain);
    put(&mut new.c_oflag, oflag::ONLCR, mode.echo);
    if mode.tabs {
        new.c_oflag |= TABS;
    }
    put(&mut new.c_lflag, lflag::ICANON, mode.edit);
    put(&mut new.c_lflag, lflag::ISIG, mode.trap);
    put(&mut new.c_lflag, lflag::ECHO, mode.echo);
    if mode.literal {
        new.c_lflag &= !ECHOCTL;
    }
    if !mode.edit {
        new.c_cc[cc::VMIN] = 1;
        new.c_cc[cc::VTIME] = 0;
        if !mode.trap {
            // No key may stay in the terminal.
            new.c_cc[cc::VLNEXT] = if BSD { 255 } else { 0 };
        }
    }
    new
}

/// The speed of a line in bits a second. Linux and Breenix have a number for each.
pub fn speed(terminal: &Termios) -> u32 {
    const LOW: [u32; 16] = [
        0, 50, 75, 110, 134, 150, 200, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200, 38400,
    ];
    const HIGH: [u32; 16] = [
        0, 57600, 115_200, 230_400, 460_800, 500_000, 576_000, 921_600, 1_000_000, 1_152_000,
        1_500_000, 2_000_000, 2_500_000, 3_000_000, 3_500_000, 4_000_000,
    ];
    if BSD {
        return terminal.c_ospeed;
    }
    let code = terminal.c_cflag;
    let table = if code & 0o10000 == 0 { LOW } else { HIGH };
    table[(code & 15) as usize]
}

pub struct Input {
    file: File,
    /// The terminal as it was.
    pub terminal: Option<Termios>,
    /// What came with the key that leads to the commands.
    rest: Vec<u8>,
    ended: bool,
}
impl Input {
    pub fn new() -> io::Result<Self> {
        let file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        Ok(Self {
            terminal: bu_sys::terminal_attributes(file.as_fd()).ok(),
            file,
            rest: Vec::new(),
            ended: false,
        })
    }
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
    pub fn size(&self) -> Option<(u16, u16)> {
        self.terminal?;
        let size = bu_sys::terminal::window_size(self.fd()).ok()?;
        Some((size.ws_col, size.ws_row))
    }
    /// Set the terminal for a session, or back to what it was. This also tells whether it is
    /// still there.
    pub fn apply(&self, new: Option<&Termios>) -> bool {
        let Some(new) = new.or(self.terminal.as_ref()) else {
            return true;
        };
        bu_sys::set_terminal_attributes(self.fd(), TCSANOW, new).is_ok()
    }
    pub fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.file.read(bytes)
    }
    /// Keep keys for the next line. A line that begins with its end is none.
    pub fn keep(&mut self, keys: &[u8]) {
        let end = |byte: &&u8| matches!(byte, b'\r' | b'\n');
        let skip = keys.iter().take_while(end).count();
        self.rest = keys[skip..].to_vec();
    }
    /// What `keep` got, for a terminal that has not shown it.
    pub fn kept(&self) -> &[u8] {
        let end = |byte: &u8| matches!(byte, b'\r' | b'\n');
        &self.rest[..self.rest.iter().position(end).unwrap_or(self.rest.len())]
    }
    /// A line without its end. Nothing means the end of the input.
    pub fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            let end = |byte: &u8| matches!(byte, b'\r' | b'\n');
            if let Some(at) = self.rest.iter().position(end) {
                let mut line: Vec<_> = self.rest.drain(..=at).collect();
                line.pop();
                return Ok(Some(line));
            }
            if self.ended {
                let line = std::mem::take(&mut self.rest);
                return Ok((!line.is_empty()).then_some(line));
            }
            let mut bytes = [0; 4096];
            match self.file.read(&mut bytes) {
                Ok(0) => self.ended = true,
                Ok(count) => self.rest.extend(&bytes[..count]),
                Err(e) => {
                    self.rest.clear();
                    return Err(e);
                }
            }
        }
    }
    /// Go on after the end of the input. A terminal can have more.
    pub fn again(&mut self) {
        self.ended = false;
    }
}

/// What the signals of a session mean.
#[derive(Clone, Copy, PartialEq)]
pub enum Event {
    Interrupt,
    Quit,
    Suspend,
    Resized,
    End(i32),
}

const CAUGHT: [i32; 6] = [SIGINT, SIGQUIT, SIGTSTP, SIGWINCH, SIGTERM, SIGHUP];

/// The signals that come here and not to the program while a connection is open.
pub struct Signals {
    seen: [u32; 6],
    old: [Sigaction; 6],
}
impl Signals {
    pub fn new() -> io::Result<Self> {
        let mut signals = Self {
            seen: CAUGHT.map(caught),
            old: [Sigaction::default(); 6],
        };
        for (signal, old) in CAUGHT.into_iter().zip(&mut signals.old) {
            sigaction(signal, None, Some(old))?;
            // nohup(1) asks for no end at a hangup.
            if !(signal == SIGHUP && old.handler == SIG_IGN) {
                sigaction(signal, Some(&Sigaction::counted()), None)?;
            }
        }
        Ok(signals)
    }
    pub fn next(&mut self) -> Option<Event> {
        for (signal, seen) in CAUGHT.into_iter().zip(&mut self.seen) {
            let now = caught(signal);
            if std::mem::replace(seen, now) != now {
                return Some(match signal {
                    SIGINT => Event::Interrupt,
                    SIGQUIT => Event::Quit,
                    SIGTSTP => Event::Suspend,
                    SIGWINCH => Event::Resized,
                    _ => Event::End(signal),
                });
            }
        }
        None
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        for (signal, old) in CAUGHT.into_iter().zip(&self.old) {
            let _ = sigaction(signal, Some(old), None);
        }
    }
}

/// Write a message, and show it at once.
pub fn say(text: &[u8]) -> io::Result<()> {
    let mut out = io::stdout();
    out.write_all(text)?;
    out.flush()
}
