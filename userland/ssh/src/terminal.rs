//! The user's terminal: what the far side is told about it, and the mode in which every key goes
//! to the far side.
use bu_ssh::{
    modes::{modes, off, INPUT, LOCAL},
    wire::Put,
};
use bu_sys::{
    terminal::{cc, iflag, lflag, oflag, TCSADRAIN},
    Termios,
};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
};

/// The terminal at the standard input, if there is one.
pub struct Terminal {
    /// How it was.
    old: Option<Termios>,
    /// Whether every key goes to the far side now.
    raw: bool,
    /// Another process sets its modes.
    alone: bool,
}
impl Terminal {
    pub fn new() -> Self {
        Self {
            old: bu_sys::terminal_attributes(fd()).ok(),
            raw: false,
            alone: false,
        }
    }
    /// Leave its modes to another process from now on.
    pub fn let_be(&mut self) {
        (self.raw, self.alone) = (false, true);
    }
    pub fn is_raw(&self) -> bool {
        self.raw
    }
    /// The modes for the far side, with the byte that ends them. Without a terminal here there are
    /// none, and the far side keeps its own. Over a shared connection the original (10.0p1) asks for
    /// each mode to be off then, so what comes back has no carriage returns and no echo.
    pub fn modes(&self, shared: bool) -> Vec<u8> {
        let none = || if shared { modes(&off()) } else { Vec::new() };
        let mut out = self.old.as_ref().map_or_else(none, modes);
        out.push(0);
        out
    }
    /// Columns, rows, and both in pixels, as messages have them.
    pub fn size(&self) -> Vec<u8> {
        let size = bu_sys::terminal::window_size(fd()).unwrap_or_default();
        let mut out = Vec::new();
        for number in [size.ws_col, size.ws_row, size.ws_xpixel, size.ws_ypixel] {
            out.number(number.into());
        }
        out
    }
    /// Let each key through, and all that comes to the screen.
    pub fn enter(&mut self) {
        let Some(old) = self.old.as_ref().filter(|_| !self.alone) else {
            return;
        };
        let new = through(old);
        self.raw = bu_sys::set_terminal_attributes(fd(), TCSADRAIN, &new).is_ok();
    }
    /// Set it back to what it was.
    pub fn leave(&mut self) {
        if let Some(old) = self.old.as_ref().filter(|_| self.raw) {
            let _ = bu_sys::set_terminal_attributes(fd(), TCSADRAIN, old);
        }
        self.raw = false;
    }
    /// The terminal may have other modes after a stop.
    pub fn look(&mut self) {
        self.old = bu_sys::terminal_attributes(fd()).ok().or(self.old);
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        self.leave();
    }
}
fn fd() -> BorrowedFd<'static> {
    // The number stays open as long as the program runs.
    static INPUT: std::sync::OnceLock<io::Stdin> = std::sync::OnceLock::new();
    INPUT.get_or_init(io::stdin).as_fd()
}
fn through(old: &Termios) -> Termios {
    let mut new = *old;
    new.c_iflag |= INPUT[0].1;
    let off = [33, 34, 35, 36, 37, 38, 39, 40];
    for (_, flag) in INPUT.iter().filter(|(mode, _)| off.contains(mode)) {
        new.c_iflag &= !flag;
    }
    debug_assert_eq!(new.c_iflag & iflag::IXON, 0);
    new.c_lflag &= !(lflag::ISIG | lflag::ICANON | lflag::ECHO | lflag::ECHOE);
    new.c_lflag &= !(lflag::ECHOK | lflag::ECHONL | LOCAL[9].1);
    new.c_oflag &= !oflag::OPOST;
    new.c_cc[cc::VMIN] = 1;
    new.c_cc[cc::VTIME] = 0;
    new
}

#[test]
fn every_key_goes_through() {
    let mut from = Termios::default();
    from.c_iflag = iflag::ICRNL | iflag::IXON;
    from.c_lflag = lflag::ECHO | lflag::ISIG;
    from.c_oflag = oflag::OPOST | oflag::ONLCR;
    let raw = through(&from);
    assert_eq!((raw.c_iflag, raw.c_lflag), (INPUT[0].1, 0));
    assert_eq!(raw.c_oflag & oflag::OPOST, 0);
}
