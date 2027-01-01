//! A program with a terminal of its own.
use bu_sys::{
    events::{Interest, Poller},
    terminal::{Termios, Winsize, TCSANOW},
    IUTF8,
};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsFd, AsRawFd},
    path::Path,
    process::Command,
};

/// What no program may have waiting for it.
const MOST: usize = 1 << 26;

/// Start a program on a new terminal of so many columns and rows, with these modes if there are any. The answer is
/// the other end of the terminal, the program's number, and the terminal's name.
pub fn start(mut child: Command, size: &Winsize, utf8: bool, modes: Option<&Termios>) -> io::Result<(File, i32, String)> {
    let (master, slave) = bu_sys::process::terminal_pair()?;
    bu_sys::terminal::set_window_size(master.as_fd(), size)?;
    if let Ok(own) = bu_sys::terminal_attributes(slave.as_fd()) {
        let modes = match modes {
            // Its speeds stay, because one of 0 would hang it up.
            Some(modes) => Termios { c_ispeed: own.c_ispeed, c_ospeed: own.c_ospeed, ..*modes },
            // One erase of the terminal's own line editor takes a whole character.
            None => Termios { c_iflag: if utf8 { own.c_iflag | IUTF8 } else { own.c_iflag & !IUTF8 }, ..own },
        };
        // This does not wait until all is read: others can write to this terminal already, and only we read.
        let _ = bu_sys::set_terminal_attributes(slave.as_fd(), TCSANOW, &modes);
    }
    let tty = bu_sys::identity::session::terminal_name(slave.as_raw_fd());
    bu_sys::launch::give_terminal(&mut child, slave, [true; 3])?;
    bu_sys::launch::new_session(&mut child, false);
    // The server itself waits for its signals.
    bu_sys::launch::ordinary(&mut child, 0, None);
    bu_sys::launch::usual_signals(&mut child);
    bu_sys::launch::controlling_stdout(&mut child);
    let started = child.spawn()?;
    drop(child);
    bu_sys::nonblocking(master.as_fd())?;
    Ok((master, started.id() as i32, tty.map(|name| Path::new("/dev").join(name).display().to_string()).unwrap_or_default()))
}

/// Text on its way to a program that may not read it yet.
#[derive(Default)]
pub struct Typed {
    waiting: VecDeque<u8>,
    /// Another program waits at the same end of the terminal, and so only a byte for which there is room can be written without a wait.
    pub careful: bool,
    /// What the program writes is not for us to read now.
    pub mute: bool,
    /// Whether we wait for anything to read, and for room to write.
    watched: (bool, bool),
}

impl Typed {
    pub fn write(&mut self, terminal: &mut File, bytes: &[u8]) {
        let mut rest = bytes;
        while !self.careful && self.waiting.is_empty() && !rest.is_empty() {
            match terminal.write(rest) {
                Ok(0) => break,
                Ok(count) => rest = &rest[count..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        self.keep(rest);
    }

    /// Text for a program that comes later.
    pub fn keep(&mut self, bytes: &[u8]) {
        if self.waiting.len() + bytes.len() <= MOST { self.waiting.extend(bytes); }
    }

    /// The program can read again.
    pub fn flush(&mut self, terminal: &mut File) {
        while !self.waiting.is_empty() {
            let most = if self.careful { 1 } else { usize::MAX };
            let next = self.waiting.as_slices().0;
            match terminal.write(&next[..next.len().min(most)]) {
                Ok(count) if count > 0 => { self.waiting.drain(..count); }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                _ => break,
            }
            if self.careful { break; }
        }
    }

    fn wanted(&self) -> ((bool, bool), Interest) {
        let wanted = (!self.mute, !self.waiting.is_empty());
        (wanted, match wanted { (true, true) => Interest::Both, (true, false) => Interest::Read, (false, true) => Interest::Write, (false, false) => Interest::Nothing })
    }

    /// Wait for the terminal of a new program.
    pub fn join(&mut self, terminal: &File, poller: &mut Poller, token: u64) -> io::Result<()> {
        let (wanted, interest) = self.wanted();
        self.watched = wanted;
        poller.add(terminal.as_fd(), token, interest)
    }

    /// Wait for the terminal to take more, if there is more, and for what the program writes, if that is read here.
    pub fn watch(&mut self, terminal: &File, poller: &mut Poller, token: u64) {
        let (wanted, interest) = self.wanted();
        if wanted == self.watched { return; }
        self.watched = wanted;
        let _ = poller.change(terminal.as_fd(), token, interest);
    }
}

/// Take what is there now of what a program wrote: how much it is, and whether the terminal is still there.
pub fn read_once(terminal: &mut File, buffer: &mut [u8]) -> (usize, bool) {
    match terminal.read(buffer) {
        Ok(count) => (count, count > 0),
        Err(error) => (0, matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock)),
    }
}

/// Take what a program wrote, as much as fits: how much it is, and whether the terminal is still there.
pub fn read(terminal: &mut File, buffer: &mut [u8]) -> (usize, bool) {
    let mut used = 0;
    while used < buffer.len() {
        match terminal.read(&mut buffer[used..]) {
            Ok(0) => return (used, false),
            Ok(count) => used += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return (used, error.kind() == io::ErrorKind::WouldBlock),
        }
    }
    (used, true)
}
