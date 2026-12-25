//! The terminal, and what the user types there.
use crate::{keys::Keys, session::Mode};
use bu_sys::{
    handlers::caught,
    screen::{DISABLED, ECHOCTL, EXPAND_TABS},
    signal::{
        sigaction, Sigaction, SIGHUP, SIGINT, SIGPIPE, SIGQUIT, SIGTERM, SIGTSTP, SIGWINCH, SIG_IGN,
    },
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

fn put(flags: &mut u32, bits: u32, on: bool) {
    *flags = if on { *flags | bits } else { *flags & !bits };
}

/// The terminal of the user, changed for a mode, and whether the key for the echo has its
/// meaning.
pub fn settings(old: &Termios, mode: Mode, keys: &Keys, echo: bool) -> Termios {
    let mut new = *old;
    keys.apply(&mut new, echo);
    put(&mut new.c_iflag, iflag::IXON | IXOFF, mode.flow);
    put(&mut new.c_iflag, IXANY, mode.flow && mode.any);
    put(&mut new.c_iflag, iflag::ICRNL, mode.edit);
    put(&mut new.c_oflag, oflag::OPOST, !mode.plain);
    put(&mut new.c_oflag, oflag::ONLCR, mode.echo);
    if mode.tabs {
        new.c_oflag |= EXPAND_TABS;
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
            new.c_cc[cc::VLNEXT] = DISABLED;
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
    /// What came with the key that leads to the commands, or with a line there. What no
    /// command takes is for the server.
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
    /// The next keys are here already.
    pub fn waits(&self) -> bool {
        !self.rest.is_empty()
    }
    pub fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.rest.is_empty() {
            return self.file.read(bytes);
        }
        let count = self.rest.len().min(bytes.len());
        bytes[..count].copy_from_slice(&self.rest[..count]);
        self.rest.drain(..count);
        Ok(count)
    }
    /// Keep keys for the next line. A line that begins with its end is none.
    pub fn keep(&mut self, keys: &[u8]) {
        let end = |byte: &&u8| matches!(byte, b'\r' | b'\n');
        let skip = keys.iter().take_while(end).count();
        self.rest.splice(..0, keys[skip..].iter().copied());
    }
    /// What `keep` got, for a terminal that has not shown it.
    pub fn kept(&self) -> &[u8] {
        let end = |byte: &u8| matches!(byte, b'\r' | b'\n');
        &self.rest[..self.rest.iter().position(end).unwrap_or(self.rest.len())]
    }
    /// A line without its end. Nothing means the end of the input.
    pub fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        // The key Enter can be a carriage return. In a file, that is only a part of an end.
        let keys = self.terminal.is_some();
        loop {
            let end = |byte: &u8| *byte == b'\n' || keys && *byte == b'\r';
            if let Some(at) = self.rest.iter().position(end) {
                let mut line: Vec<_> = self.rest.drain(..=at).collect();
                line.pop();
                line.pop_if(|byte| *byte == b'\r');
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

/// The signals that come here and not to the program while a connection is open. A closed
/// output is an error then, so that the terminal is set back before the program ends.
pub struct Signals {
    seen: [u32; 6],
    old: [Sigaction; 6],
    pipe: Sigaction,
}
impl Signals {
    pub fn new() -> io::Result<Self> {
        let mut signals = Self {
            seen: CAUGHT.map(caught),
            old: [Sigaction::default(); 6],
            pipe: Sigaction::default(),
        };
        let ignore = Sigaction::ignore();
        sigaction(SIGPIPE, Some(&ignore), Some(&mut signals.pipe))?;
        for (signal, old) in CAUGHT.into_iter().zip(&mut signals.old) {
            sigaction(signal, None, Some(old))?;
            // nohup(1) asks for no end at a hangup.
            if !(signal == SIGHUP && old.handler == SIG_IGN) {
                sigaction(signal, Some(&Sigaction::counted()), None)?;
            }
        }
        Ok(signals)
    }
    /// One came that can end the program. `next` still has it.
    pub fn ended(&self) -> bool {
        let ends = |signal| matches!(signal, SIGINT | SIGQUIT | SIGTERM | SIGHUP);
        let mut all = CAUGHT.into_iter().zip(&self.seen);
        all.any(|(signal, seen)| ends(signal) && caught(signal) != *seen)
    }
    /// The keys of the user were for another program.
    pub fn forget_keys(&mut self) {
        for (signal, seen) in CAUGHT.into_iter().zip(&mut self.seen) {
            if matches!(signal, SIGINT | SIGQUIT | SIGTSTP) {
                *seen = caught(signal);
            }
        }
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
        let _ = sigaction(SIGPIPE, Some(&self.pipe), None);
    }
}

/// While another program has the terminal, the keys that end one are for it alone, and the one
/// that stops a program stops both, as a shell expects it.
pub struct Aside([(i32, Sigaction); 3]);
impl Aside {
    pub fn new() -> io::Result<Self> {
        let mut aside =
            Self([SIGINT, SIGQUIT, SIGTSTP].map(|signal| (signal, Sigaction::default())));
        for (signal, old) in &mut aside.0 {
            sigaction(*signal, None, Some(old))?;
            // A program that starts keeps what is ignored, and gets the usual for the rest.
            if old.handler != SIG_IGN {
                let new = match *signal {
                    SIGTSTP => Sigaction::default_action(),
                    _ => Sigaction::counted(),
                };
                sigaction(*signal, Some(&new), None)?;
            }
        }
        Ok(aside)
    }
}
impl Drop for Aside {
    fn drop(&mut self) {
        for (signal, old) in &self.0 {
            let _ = sigaction(*signal, Some(old), None);
        }
    }
}

/// Write a message, and show it at once.
pub fn say(text: &[u8]) -> io::Result<()> {
    let mut out = bu_sys::stdout();
    out.write_all(text)?;
    out.flush()
}
