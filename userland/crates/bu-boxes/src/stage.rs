//! The terminal while boxes are on it, and how it is left.
use crate::grid::{Grid, Lines};
use bu_screen::{entry, template, Decoder, Event, Input, InputMode, Key, Screen, Terminal};
use bu_sys::{
    handlers::guard,
    signal::{
        kill, SIGABRT, SIGBUS, SIGFPE, SIGHUP, SIGILL, SIGINT, SIGPIPE, SIGQUIT, SIGSEGV, SIGTERM,
    },
    terminal::window_size,
};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, BufWriter, Write},
    os::fd::AsFd,
    time::Duration,
};

/// XTerm Control Sequences: DECSET 1000, press and release, and 1006, its reports in digits.
const MOUSE: [&[u8]; 2] = [b"\x1b[?1000h\x1b[?1006h", b"\x1b[?1006l\x1b[?1000l"];

/// What a program asks of the terminal.
pub struct Wishes {
    /// None for a box that reads no key, whose standard input is for something else.
    pub keys: Option<InputMode>,
    pub mouse: bool,
    /// Use the second screen of a terminal that has one.
    pub alternate: bool,
    /// Erase the last row when the boxes stay on the screen.
    pub free_row: bool,
}

pub struct Stage {
    /// None once the terminal was left.
    screen: Option<Screen<BufWriter<File>>>,
    /// The same terminal, for what stands beside the frames.
    out: File,
    tty: Option<Terminal>,
    /// Whether the keys come from a file or a pipe, which has no size and no mouse.
    is_stream: bool,
    /// Whether they are over. Then a box that needs one has no terminal any more.
    pub is_over: bool,
    keys: Decoder,
    /// What was typed before there was a box for it.
    kept: VecDeque<Key>,
    alternate: bool,
    lines: Lines,
    colors: u16,
    /// Whether the terminal can hide its cursor.
    hides: bool,
    mouse: bool,
    free_row: bool,
    pub rows: usize,
    pub columns: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Got {
    Key(Key),
    /// A button of the mouse went down here, counted from 0.
    Click(usize, usize),
    /// Another size, or another program had the terminal: draw everything again.
    Resize,
    Timeout,
    /// The terminal is gone, or a signal asks for the end.
    End(Option<i32>),
}

/// Whether the terminal shows colors.
pub fn has_colors() -> bool {
    let term = std::env::var("TERM").unwrap_or_default();
    entry(&term).is_none_or(|e| e.colors >= 8)
}

impl Stage {
    /// Take the terminal. The boxes go to `out`.
    pub fn open(out: File, wishes: &Wishes) -> io::Result<Self> {
        let term = std::env::var("TERM").unwrap_or_default();
        let tty = match wishes.keys {
            Some(mode) => {
                let tty = Terminal::open_in(mode)?;
                tty.end_on(&[SIGTERM, SIGINT, SIGQUIT, SIGHUP, SIGPIPE]);
                Some(tty)
            }
            None => {
                // Nothing here waits for a signal, so each ends the program at once.
                let ends = [
                    SIGHUP, SIGINT, SIGQUIT, SIGPIPE, SIGTERM, SIGABRT, SIGBUS, SIGFPE, SIGILL,
                    SIGSEGV,
                ];
                guard::leave_on(&ends, b"")?;
                None
            }
        };
        let is_stream = matches!(wishes.keys, Some(InputMode::Stream));
        // What is in no list of ours is taken for a relative of xterm.
        let alternate =
            wishes.alternate && (entry(&term).is_none() || template(&term, "smcup", b"").is_some());
        let writer = BufWriter::with_capacity(1 << 14, out.try_clone()?);
        // A panic ends the program without the end of this value.
        guard::screen(Some(out.as_fd()), alternate);
        let mut screen = match alternate {
            true => Screen::new(writer, true)?,
            false => Screen::primary(writer, true),
        };
        let hides = entry(&term).is_none() || template(&term, "civis", b"").is_some();
        if hides {
            screen.show_cursor(false)?;
        }
        let reports = !matches!(
            &*term,
            "ansi" | "cygwin" | "dumb" | "pcansi" | "vt100" | "vt102" | "vt220"
        );
        let mouse = wishes.mouse && reports && tty.is_some() && !is_stream;
        let mut stage = Self {
            screen: Some(screen),
            out,
            tty,
            is_stream,
            is_over: false,
            keys: Decoder::whole_csi(),
            kept: VecDeque::new(),
            alternate,
            lines: Lines::of_terminal(&term),
            colors: entry(&term).map_or(8, |e| e.colors),
            hides,
            mouse,
            free_row: wishes.free_row,
            rows: 24,
            columns: 80,
        };
        stage.measure();
        if mouse {
            stage.out.write_all(MOUSE[0])?;
        }
        Ok(stage)
    }

    fn measure(&mut self) {
        (self.rows, self.columns) = match &self.tty {
            Some(tty) if !self.is_stream => tty.size(),
            _ => match window_size(self.out.as_fd()) {
                Ok(size) if size.ws_row > 0 && size.ws_col > 0 => {
                    (size.ws_row.into(), size.ws_col.into())
                }
                _ => (24, 80),
            },
        };
    }

    /// Show the cells. Only what changed is written.
    pub fn show(&mut self, grid: &Grid) -> io::Result<()> {
        let Some(screen) = &mut self.screen else {
            return Ok(());
        };
        let (row, column) = grid.cursor;
        let lines = grid.to_lines(self.lines, self.colors);
        if self.hides || grid.cursor_shown {
            screen.show_cursor(grid.cursor_shown)?;
        }
        screen.draw_at(grid.rows, grid.columns, &lines, row + 1, column + 1)
    }

    /// Write everything again with the next frame, whatever the terminal shows.
    pub fn refresh(&mut self) {
        if let Some(screen) = &mut self.screen {
            screen.invalidate();
        }
    }

    pub fn bell(&mut self) {
        if let Some(screen) = &mut self.screen {
            screen.bell();
        }
    }

    /// Whether a key was typed that nobody has read yet.
    pub fn has_input(&self) -> bool {
        !self.kept.is_empty()
            || self.keys.is_waiting()
            || self.tty.as_ref().is_some_and(Terminal::has_input)
    }

    /// Wait for a key, at most so long.
    pub fn read(&mut self, timeout: Duration) -> io::Result<Got> {
        match self.kept.pop_front() {
            Some(key) => Ok(Got::Key(key)),
            None if self.is_over => Ok(Got::End(None)),
            None => self.read_new(timeout),
        }
    }

    /// Look for what cannot wait until there is a box: a signal, another size, the end of the
    /// terminal, and an Escape that nothing was typed before. The other keys are kept for the box.
    pub fn glance(&mut self) -> io::Result<Got> {
        if self.is_over {
            return self.rest(Duration::ZERO);
        }
        match self.read_new(Duration::ZERO)? {
            Got::Key(key) if key != Key::Escape || !self.kept.is_empty() => {
                self.kept.push_back(key);
                Ok(Got::Timeout)
            }
            Got::End(None) if self.is_over => Ok(Got::Timeout),
            got => Ok(got),
        }
    }

    fn read_new(&mut self, timeout: Duration) -> io::Result<Got> {
        let Some(tty) = &mut self.tty else {
            std::thread::sleep(timeout);
            return Ok(Got::Timeout);
        };
        let input = self.keys.read_distinct_lf(tty, timeout)?;
        self.take(input)
    }

    /// Wait without a look at the keys: what is typed stays for the next box.
    pub fn rest(&mut self, time: Duration) -> io::Result<Got> {
        let Some(tty) = &mut self.tty else {
            std::thread::sleep(time);
            return Ok(Got::Timeout);
        };
        let input = match tty.rest(time)? {
            Event::Resize => Input::Resize,
            Event::Suspend => Input::Suspend,
            Event::Signal(signal) => Input::Signal(signal),
            Event::Key(_) | Event::Eof | Event::Timeout => Input::Timeout,
        };
        self.take(input)
    }

    fn take(&mut self, input: Input) -> io::Result<Got> {
        let Some(tty) = &mut self.tty else {
            return Ok(Got::Timeout);
        };
        Ok(match input {
            Input::Key(Key::Unknown(report)) if self.mouse => match click(&report) {
                Some((row, column)) => Got::Click(row, column),
                None => Got::Key(Key::Unknown(report)),
            },
            Input::Key(key) => Got::Key(key),
            Input::Resize => {
                self.measure();
                self.refresh();
                Got::Resize
            }
            Input::Suspend => {
                if self.mouse {
                    self.out.write_all(MOUSE[1])?;
                }
                if let Some(screen) = &mut self.screen {
                    screen.suspend(tty, false)?;
                }
                if self.mouse {
                    self.out.write_all(MOUSE[0])?;
                }
                self.measure();
                self.refresh();
                Got::Resize
            }
            Input::Signal(signal) => Got::End(Some(signal)),
            Input::Eof => {
                self.is_over = self.is_stream;
                Got::End(None)
            }
            Input::Timeout => Got::Timeout,
        })
    }

    /// Give the terminal back. Where it has no second screen, the boxes stay on it, and the
    /// cursor goes to the last row.
    fn leave(&mut self) {
        let Some(screen) = self.screen.take() else {
            return;
        };
        if self.mouse {
            let _ = self.out.write_all(MOUSE[1]);
        }
        if self.alternate {
            drop(screen);
            guard::screen(None, false);
            return;
        }
        // Its own end would scroll the boxes by a row.
        std::mem::forget(screen);
        let erase = if self.free_row { "\x1b[K" } else { "" };
        let text = format!("\x1b[r\x1b[{};1H\x1b(B\x1b[m{erase}\x1b[?25h", self.rows);
        let _ = self.out.write_all(text.as_bytes());
        guard::screen(None, false);
    }

    /// Leave the terminal, do the last thing, and end by the signal that asked for it, if one did.
    pub fn close(mut self, signal: Option<i32>, last: impl FnOnce()) {
        self.leave();
        // One that came after the last key counts too.
        let signal = signal.or_else(|| self.tty.as_ref()?.take_signal());
        // This gives the settings and the handlers back.
        drop(self.tty.take());
        last();
        if let Some(signal) = signal {
            let _ = kill(std::process::id() as i32, signal);
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.leave();
    }
}

/// `CSI < 0 ; column ; row M` is the press of the first button.
fn click(report: &[u8]) -> Option<(usize, usize)> {
    let text = std::str::from_utf8(report.strip_prefix(b"\x1b[<0;")?).ok()?;
    let (column, row) = text.strip_suffix('M')?.split_once(';')?;
    let place = |text: &str| text.parse::<usize>().ok()?.checked_sub(1);
    Some((place(row)?, place(column)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_has_a_place() {
        assert_eq!(click(b"\x1b[<0;5;3M"), Some((2, 4)));
        for other in [&b"\x1b[<0;5;3m"[..], b"\x1b[<64;5;3M", b"\x1b[<0;0;3M"] {
            assert_eq!(click(other), None);
        }
    }
}
