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
    signal::SignalSet,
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

/// Wait for a key. A signal of this set ends the wait, also one that came before and that nobody
/// would look at ahead of the next key: `came` says whether there was one.
pub fn wait_key(signals: SignalSet, came: impl FnOnce() -> bool) -> io::Result<()> {
    let old = signals.block()?;
    let result = if came() {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        old.wait_input(io::stdin().as_fd())
    };
    old.restore()?;
    result
}

/// What the terminal had for a read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Byte(u8),
    /// The terminal is gone.
    End,
    /// A key sent a signal. What was typed before it is gone.
    Signal,
}

/// Read the byte of a key that has come, with the present modes of the terminal. `signaled`
/// says whether a key has sent a signal that ends the line.
///
/// The terminal forgets the keys before Ctrl-C, also one that a wait has just told of. The read
/// would then wait for the next key, and nobody would see the signal. So it does not wait, and
/// a key that is gone counts as an interrupted read.
pub fn read_key(modes: &Termios, signaled: &mut dyn FnMut() -> bool) -> io::Result<Key> {
    let mut now = *modes;
    now.c_cc[cc::VMIN] = 0;
    let set = |modes| set_terminal_attributes(io::stdin().as_fd(), TCSANOW, modes);
    // This fails when the connection has ended, and the read then says so.
    let _ = set(&now);
    let mut byte = [0];
    let result = in_order(signaled, || {
        // An end stays there, and a key can come between the read and the look.
        for _ in 0..3 {
            if sys::read(0, &mut byte)? > 0 {
                return Ok(Key::Byte(byte[0]));
            }
            if !ready(Duration::ZERO)? {
                return Err(io::ErrorKind::Interrupted.into());
            }
        }
        Ok(Key::End)
    });
    let _ = set(modes);
    result
}

/// Read a key, but not one from before a signal. The shell can have it already when the signal
/// comes, and the terminal then has nothing left to forget. So a look right before the read and
/// one after it tell that key from the first one after the signal, which stays in the terminal.
fn in_order(
    signaled: &mut dyn FnMut() -> bool,
    read: impl FnOnce() -> io::Result<Key>,
) -> io::Result<Key> {
    if signaled() {
        return Ok(Key::Signal);
    }
    let key = read();
    if signaled() {
        return Ok(Key::Signal);
    }
    key
}

/// Drop the rest of a paste after a key in it sent a signal, because the
/// terminal dropped its start. Other input comes back.
pub fn after_signal(
    modes: &Termios,
    pastes: bool,
    mut signaled: impl FnMut() -> bool,
) -> io::Result<Vec<u8>> {
    let read = |signaled: &mut dyn FnMut() -> bool| read_key(modes, signaled);
    typed_after(pastes, &mut signaled, ready, read)
}

fn typed_after(
    mut pastes: bool,
    signaled: &mut dyn FnMut() -> bool,
    mut ready: impl FnMut(Duration) -> io::Result<bool>,
    mut read: impl FnMut(&mut dyn FnMut() -> bool) -> io::Result<Key>,
) -> io::Result<Vec<u8>> {
    let mut text: Vec<u8> = Vec::new();
    let start = |text: &[u8]| text.windows(PASTE.len()).rposition(|part| part == PASTE);
    loop {
        if text.ends_with(PASTE_END) && (pastes || start(&text).is_none()) {
            text.clear();
            pastes = false;
        }
        let time = match (pastes, text.is_empty()) {
            (true, _) => REST[2],
            (_, false) => REST[1],
            _ => REST[0],
        };
        let key = if ready(time)? {
            read(signaled)
        } else if signaled() {
            Ok(Key::Signal)
        } else {
            return Ok(if pastes { Vec::new() } else { text });
        };
        match key {
            Ok(Key::End) => return Ok(text),
            Ok(Key::Byte(byte)) => text.push(byte),
            // Another one, for which the terminal forgot the keys since the first. It can be in
            // a paste that began after that.
            Ok(Key::Signal) => {
                pastes |= start(&text).is_some_and(|at| !text[at..].ends_with(PASTE_END));
                text.clear();
            }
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
            let region = if shows && (settings.is(Switch::EnableActiveRegion) || self.editor.has_exchanged()) {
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

#[cfg(test)]
mod tests {
    use super::{in_order, typed_after, Key};
    use std::{cell::Cell, collections::VecDeque, time::Duration};

    /// The shell has the first key when Ctrl-C comes, or has yet to read it, or no signal comes.
    #[test]
    fn a_key_before_a_signal_is_gone() {
        let came = Cell::new(false);
        let mut signaled = || came.replace(false);
        let late = in_order(&mut signaled, || {
            came.set(true);
            Ok(Key::Byte(b'a'))
        });
        assert_eq!(late.unwrap(), Key::Signal);
        came.set(true);
        let early = in_order(&mut signaled, || panic!("the key is from after the signal"));
        assert_eq!(early.unwrap(), Key::Signal);
        let alone = in_order(&mut signaled, || Ok(Key::Byte(b'b')));
        assert_eq!(alone.unwrap(), Key::Byte(b'b'));
    }

    /// What stays of the keys after Ctrl-C, where `^` is another one.
    fn left(pastes: bool, typed: &str) -> String {
        let keys: Cell<VecDeque<u8>> = Cell::new(typed.bytes().collect());
        let next = || {
            let mut all = keys.take();
            let key = all.pop_front();
            keys.set(all);
            key
        };
        let ready = |_: Duration| {
            let all = keys.take();
            let some = !all.is_empty();
            keys.set(all);
            Ok(some)
        };
        let read = |_: &mut dyn FnMut() -> bool| {
            Ok(match next() {
                Some(b'^') => Key::Signal,
                key => Key::Byte(key.unwrap()),
            })
        };
        let text = typed_after(pastes, &mut || false, ready, read).unwrap();
        String::from_utf8(text).unwrap()
    }

    #[test]
    fn only_what_comes_after_the_last_signal_stays() {
        assert_eq!(left(false, "ls"), "ls");
        assert_eq!(left(false, "ls^pwd"), "pwd");
        assert_eq!(left(true, "rest\x1b[201~ls"), "ls");
        assert_eq!(left(false, "\x1b[200~one^two\x1b[201~ls"), "ls");
        assert_eq!(left(false, "\x1b[200~one\x1b[201~^ls"), "ls");
    }
}
