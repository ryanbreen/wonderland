//! The terminal while someone edits a line: its modes, its size, and the line on the screen.
use crate::{
    editor::Editor,
    keys::{PASTE, PASTE_END},
    screen::{Screen, Shape},
    settings::{Bell, Switch},
};
use bu_sys::{
    screen::{poll_input, DISABLED, VDISCARD},
    set_terminal_attributes, shell as sys,
    terminal::{cc, iflag, lflag, window_size, TCSADRAIN, TCSANOW},
    Termios,
};
use bu_terminfo::Entry;
use std::{
    ffi::OsStr,
    io,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::ffi::OsStrExt,
    },
    time::Duration,
};

/// How long input after the signal of a key can take to come, if it was
/// pasted with it: the first byte, one after others, and one in a paste.
const REST: [Duration; 3] = [
    Duration::from_millis(20),
    Duration::from_millis(50),
    Duration::from_secs(2),
];

/// How long the screen shows a visible bell.
const FLASH: Duration = Duration::from_millis(100);

/// Where the text of the editor goes.
pub trait Output {
    fn show(&self, text: &[u8]);
    /// The value of `TERM`.
    fn terminal(&self) -> Option<Vec<u8>>;
}

/// Give the terminal other modes once it has shown what was written. A child that ends
/// during that wait interrupts it, and the modes still have to change.
pub fn change_modes(terminal: BorrowedFd<'_>, modes: &Termios) -> io::Result<()> {
    loop {
        match set_terminal_attributes(terminal, TCSADRAIN, modes) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

/// The terminal while the editor has it. The old modes come back with the
/// end of this value.
pub struct Raw {
    pub normal: Termios,
    pub modes: Termios,
}

impl Raw {
    pub fn new(normal: Termios, hidden: bool, bash: bool) -> io::Result<Self> {
        let mut modes = normal;
        if hidden {
            modes.c_lflag &= !lflag::ECHOK;
        }
        modes.c_lflag &= !(lflag::ICANON | lflag::ECHO);
        if bash {
            modes.c_iflag &= !(iflag::ICRNL | iflag::INLCR);
        }
        (modes.c_cc[cc::VMIN], modes.c_cc[cc::VTIME]) = (1, 0);
        // The editor has keys of its own for these.
        modes.c_cc[cc::VLNEXT] = DISABLED;
        modes.c_cc[VDISCARD] = DISABLED;
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        {
            modes.c_cc[cc::VDSUSP] = DISABLED;
        }
        let raw = Self { normal, modes };
        raw.set()?;
        Ok(raw)
    }

    pub fn set(&self) -> io::Result<()> {
        change_modes(io::stdin().as_fd(), &self.modes)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        // If the terminal is gone, the next read says so.
        let _ = change_modes(io::stdin().as_fd(), &self.normal);
    }
}

pub fn told_window() -> bu_sys::terminal::Winsize {
    let size = window_size(io::stdin().as_fd());
    let size = size.or_else(|_| window_size(io::stderr().as_fd()));
    size.unwrap_or_default()
}

/// The rows and the columns of the screen. A terminal such as a serial line
/// does not tell them, and counts as one of the usual size.
pub fn window() -> (usize, usize) {
    let size = told_window();
    let or = |count: u16, usual| match count {
        0 => usual,
        count => count.into(),
    };
    (or(size.ws_row, 24), or(size.ws_col, 80))
}

/// Read the byte of a key that has come, with the present modes of the terminal. Without a
/// result, the terminal is gone.
///
/// The terminal forgets the keys before Ctrl-C, also one that a wait has just told of. The read
/// would then wait for the next key, and nobody would see the signal. So it does not wait, and
/// a key that is gone counts as an interrupted read.
pub fn read_key(modes: &Termios) -> io::Result<Option<u8>> {
    let mut now = *modes;
    now.c_cc[cc::VMIN] = 0;
    let set = |modes| set_terminal_attributes(io::stdin().as_fd(), TCSANOW, modes);
    // This fails when the connection has ended, and the read then says so.
    let _ = set(&now);
    let mut byte = [0];
    let mut read = || {
        // An end stays there, and a key can come between the read and the look.
        for _ in 0..3 {
            if sys::read(0, &mut byte)? > 0 {
                return Ok(Some(byte[0]));
            }
            if !ready(Duration::ZERO)? {
                return Err(io::ErrorKind::Interrupted.into());
            }
        }
        Ok(None)
    };
    let result = read();
    let _ = set(modes);
    result
}

/// Drop the rest of a paste after a key in it sent a signal, because the
/// terminal dropped its start. Other input comes back.
pub fn after_signal(
    modes: &Termios,
    first: Option<u8>,
    mut pastes: bool,
    mut signaled: impl FnMut() -> bool,
) -> io::Result<Vec<u8>> {
    let mut text: Vec<u8> = first.into_iter().collect();
    loop {
        if text.ends_with(PASTE_END) {
            let starts = text.windows(PASTE.len()).rposition(|part| part == PASTE);
            if pastes || starts.is_none() {
                text.clear();
                pastes = false;
            }
        }
        let time = match (pastes, text.is_empty()) {
            (true, _) => REST[2],
            (_, false) => REST[1],
            _ => REST[0],
        };
        if !ready(time)? {
            // The next one in the same paste ends the wait as well.
            if signaled() {
                continue;
            }
            return Ok(if pastes { Vec::new() } else { text });
        }
        match read_key(modes) {
            Ok(None) => return Ok(text),
            Ok(Some(byte)) => text.push(byte),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

pub fn ready(timeout: Duration) -> io::Result<bool> {
    match poll_input(Some(io::stdin().as_fd()), timeout) {
        // The caller looks for signals before it reads.
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(false),
        result => result,
    }
}

/// The line on the screen while it is edited.
pub struct Drawing<'a> {
    pub editor: &'a mut Editor,
    pub screen: Screen,
    pub out: Vec<u8>,
    /// Whether text of the editor is below the line, which waits for keys.
    pub below: bool,
    pub plain: bool,
    pub paste: bool,
    pub hidden: bool,
}

impl Drawing<'_> {
    fn shape(&self) -> Shape {
        Shape {
            rows: self.editor.size.0,
            columns: self.editor.size.1,
            bytewise: self.editor.bytewise,
            octal: !self.editor.settings.is(Switch::OutputMeta),
            plain: self.plain,
            scrolls: self.editor.settings.is(Switch::HorizontalScrollMode)
                || self.editor.size.0 == 1,
        }
    }

    pub fn start(&mut self) {
        let prompt = self.editor.full_prompt();
        self.screen.start(&prompt, self.shape(), &mut self.out);
        self.below = false;
    }

    pub fn draw(&mut self) {
        if !self.below {
            let (prompt, mut line, mut point, region) = self.editor.view();
            if self.hidden {
                (line, point) = (Vec::new(), 0);
            }
            let settings = &self.editor.settings;
            self.screen.colors.clone_from(&settings.colors);
            let shows = settings.colors[0]
                .as_ref()
                .map_or(true, |own| !own.is_empty());
            let region = if shows && settings.is(Switch::EnableActiveRegion) {
                region
            } else {
                0..0
            };
            self.screen
                .draw(&prompt, &line, point, region, &mut self.out);
        }
    }

    /// Draw the line, and go to the row after it.
    pub fn finish(&mut self) {
        if !self.below {
            self.draw();
            self.screen.finish(&mut self.out);
        }
    }

    /// Remove the line, for a new start in its place.
    pub fn erase(&mut self) {
        if !self.below {
            self.screen.erase(self.editor.size.1, &mut self.out);
            self.screen.begin(self.shape());
        }
        self.below = false;
    }

    /// Let the terminal tell a paste from typing, or no longer.
    pub fn mark_pastes(&mut self, on: bool) {
        if self.paste {
            self.out.extend(if on {
                &b"\x1b[?2004h"[..]
            } else {
                b"\x1b[?2004l\r"
            });
        }
    }

    pub fn write(&mut self, to: &impl Output) {
        let bells = self.editor.take_bells();
        let flash = (bells > 0 && self.editor.settings.bell == Bell::Visible)
            .then(|| to.terminal())
            .flatten()
            .and_then(|name| Entry::load(OsStr::from_bytes(&name)).ok())
            .and_then(|entry| entry.text("flash").map(<[u8]>::to_vec));
        if let Some(flash) = flash {
            // The two parts are the start and the end of the flash.
            let at = flash.windows(2).position(|part| part == b"$<");
            let (start, end) = flash.split_at(at.unwrap_or(flash.len()));
            to.show(&[&std::mem::take(&mut self.out)[..], start].concat());
            if !end.is_empty() {
                std::thread::sleep(FLASH);
                self.out.extend(bu_terminfo::unpadded(end));
            }
        } else {
            self.out.extend(std::iter::repeat_n(7, bells));
        }
        if !self.out.is_empty() {
            to.show(&std::mem::take(&mut self.out));
        }
    }
}
