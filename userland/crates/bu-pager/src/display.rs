//! Terminal profiles from the navigate and start PTY captures. bu-screen
//! owns signal handling and restores saved attributes when dropped.
use super::{
    layout::{printable, Page},
    options::Options,
};
use bu_bytes::ByteSlice;
use bu_screen::{InputMode, Screen, Terminal};
use bu_sys::{
    screen,
    signal::{sigaction, Sigaction, SIGINT, SIGQUIT, SIGTSTP},
    terminal::{window_size, Termios, TCSANOW},
};
use std::{
    io::{self, Write},
    os::fd::AsFd,
    time::{Duration, Instant},
};

// bu-screen's xterm leave sequence ends with DECCKM reset and DECKPNM.
// Keep both transitions out of --no-keypad sessions.
struct Output {
    keypad: bool,
    /// What goes out with the next flush, so that a screen is one write.
    held: Vec<u8>,
}
impl Write for Output {
    fn write(&mut self, s: &[u8]) -> io::Result<usize> {
        let bytes = if self.keypad {
            s
        } else {
            s.strip_suffix(b"\x1b[?1l\x1b>").unwrap_or(s)
        };
        self.held.extend_from_slice(bytes);
        Ok(s.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        let held = std::mem::take(&mut self.held);
        let mut out = bu_sys::stdout();
        out.write_all(&held)?;
        out.flush()
    }
}

/// The part of a line that is typed around the cursor that has room in the
/// last row: what stands before the cursor, and what stands behind it.
fn fit<'a>(before: &'a [u8], after: &'a [u8], cols: usize) -> (&'a [u8], &'a [u8]) {
    let room = cols.saturating_sub(1).max(1);
    let mut starts = before.unit_indices().map(|(at, _)| at);
    let from = starts.find(|&at| bu_screen::columns(&before[at..]) <= room);
    let before = &before[from.unwrap_or(before.len())..];
    let room = room.saturating_sub(bu_screen::columns(before));
    let ends = after.unit_indices().map(|(at, unit)| at + unit.width());
    let mut fitting = ends.take_while(|&end| bu_screen::columns(&after[..end]) <= room);
    (before, &after[..fitting.by_ref().last().unwrap_or(0)])
}

/// What shows of a prompt.
fn end_of(text: &[u8], cols: usize) -> Vec<u8> {
    let wide = bu_screen::columns(text);
    if wide < cols {
        return text.to_vec();
    }
    let mut out = Vec::new();
    let mut at = 0;
    for (i, unit) in text.unit_indices() {
        let part = &text[i..i + unit.width()];
        if at + cols >= wide && bu_screen::columns(&out) + bu_screen::columns(part) < cols {
            out.extend_from_slice(part);
        }
        at += bu_screen::columns(part);
    }
    out
}

/// Give the rows of a message their look, behind a mark in front of it.
fn dress(rows: &mut [Vec<u8>], mark: usize, style: &[u8]) {
    for (i, row) in rows.iter_mut().enumerate() {
        let from = if i == 0 { mark.min(row.len()) } else { 0 };
        row.splice(from..from, style.iter().copied());
        row.extend_from_slice(b"\x1b[m");
    }
}

/// A message in rows of the screen.
fn fold(text: &[u8], cols: usize) -> Vec<Vec<u8>> {
    let mut rows = vec![Vec::new()];
    let mut used = 0;
    for (at, unit) in text.unit_indices() {
        let part = &text[at..at + unit.width()];
        let width = bu_screen::columns(part);
        if used + width > cols && used > 0 {
            rows.push(Vec::new());
            used = 0;
        }
        used += width;
        if let Some(row) = rows.last_mut() {
            row.extend_from_slice(part)
        }
    }
    rows
}

/// What stands in the last row.
pub(crate) enum Bottom<'a> {
    /// The end of a long prompt shows, up to the last column but one.
    Prompt(&'a [u8]),
    /// A long message moves the text up.
    Message(&'a [u8]),
    /// A command that is typed, with the text before and behind the cursor.
    Typed(&'a [u8], &'a [u8]),
}

/// XTerm Control Sequences: report buttons, in the SGR form.
const MOUSE_ON: &[u8] = b"\x1b[?1000h\x1b[?1006h";
const MOUSE_OFF: &[u8] = b"\x1b[?1006l\x1b[?1000l";

/// What stands before the prompt while a filter hides lines.
pub(crate) const FILTERED: &[u8] = b"& ";

pub(crate) struct Display {
    pub tty: Terminal,
    attrs: Termios,
    screen: Option<Screen<Output>>,
    /// -X, or -+X while less runs, counts from the next file.
    primary: bool,
    pub drawn: bool,
    /// The rows of the last picture under -X.
    height: usize,
    /// How many rows a long message moved the text up.
    pub raised: usize,
    /// Whether the terminal reports its mouse.
    mouse: bool,
    /// LESS_LINES and LESS_COLUMNS, and then LINES and COLUMNS.
    given: [Option<isize>; 4],
    redraw: Vec<Vec<u8>>,
    /// The last bell for the start or the end of the text.
    rung: Option<Instant>,
}

impl Display {
    pub fn new(opt: &Options) -> io::Result<Self> {
        let mut attrs = bu_sys::terminal_attributes(io::stdout().as_fd())?;
        let tty = Terminal::open_in(InputMode::Prompt)?;
        // ^\ does nothing here, and still ends a command that less runs.
        sigaction(SIGQUIT, Some(&Sigaction::counted()), None)?;
        attrs.c_lflag &= !(screen::ICANON | screen::ECHO | screen::ECHONL);
        attrs.c_cc[screen::VMIN] = 1;
        attrs.c_cc[screen::VTIME] = 0;
        // Expand tabs and disable flow control, discard, and literal-next keys.
        attrs.c_lflag &= !(screen::ECHOE | screen::ECHOK);
        attrs.c_oflag |= screen::EXPAND_TABS;
        for slot in [
            screen::VSTART,
            screen::VSTOP,
            screen::VDISCARD,
            screen::VLNEXT,
            // ^Y is a command, and not a stop.
            #[cfg(any(target_os = "macos", target_os = "freebsd"))]
            bu_sys::terminal::cc::VDSUSP,
        ] {
            attrs.c_cc[slot] = screen::DISABLED;
        }
        let number = |name: &str| opt.env(name)?.to_str()?.trim().parse().ok();
        let display = Self {
            mouse: false,
            given: ["LESS_LINES", "LESS_COLUMNS", "LINES", "COLUMNS"].map(number),
            tty,
            attrs,
            screen: None,
            primary: opt.primary,
            drawn: false,
            height: 0,
            raised: 0,
            redraw: Vec::new(),
            rung: None,
        };
        display.resume()?;
        Ok(display)
    }
    pub fn resume(&self) -> io::Result<()> {
        if !self.tty.stopping() {
            bu_sys::set_terminal_attributes(io::stdout().as_fd(), TCSANOW, &self.attrs)?;
        }
        Ok(())
    }
    pub fn suspend(&mut self) -> io::Result<()> {
        // The shell must not get what the mouse does as keys.
        let mouse = self.mouse;
        self.set_mouse(false)?;
        if let Some(screen) = &mut self.screen {
            screen.suspend(&self.tty, true)?;
        } else {
            bu_sys::process::kill(std::process::id() as i32, bu_sys::signal::SIGSTOP)?;
        }
        self.set_mouse(mouse)?;
        self.resume()
    }

    /// The rows and columns of the screen.
    pub fn size(&self) -> (usize, usize) {
        let window = window_size(io::stdout().as_fd()).unwrap_or_default();
        let [rows, cols, ..] = self.given;
        let size = |own: Option<isize>, window: u16, other: Option<isize>, usual: usize| {
            let known = usize::from(window);
            // The terminal knows best, and a program that calls less knows better.
            let known = if known > 0 {
                known
            } else {
                other.filter(|&n| n > 0).map_or(usual, |n| n as usize)
            };
            match own {
                Some(n) if n > 0 => n as usize,
                Some(n) => known.saturating_sub(n.unsigned_abs()).max(1),
                None => known,
            }
        };
        (
            size(rows, window.ws_row, self.given[2], 24),
            size(cols, window.ws_col, self.given[3], 80),
        )
    }

    /// Give the terminal to a command, with `line` under the text.
    pub fn leave(&mut self, line: &[u8]) -> io::Result<()> {
        let rows = self.size().0;
        let mut out = bu_sys::stdout();
        if self.screen.is_some() {
            write!(out, "\x1b[{rows};1H")?;
        }
        out.write_all(b"\r\x1b[K")?;
        out.write_all(line)?;
        out.flush()?;
        drop(out);
        self.set_mouse(false)?;
        drop(self.screen.take());
        self.drawn = false;
        self.tty.restore()
    }
    /// Take the terminal back. An interrupt was for the command.
    pub fn enter(&mut self) -> io::Result<bool> {
        let interrupted = self.interrupted()?;
        self.resume()?;
        Ok(interrupted)
    }
    /// Take an interrupt that was not for less. Any other signal still is.
    pub fn interrupted(&self) -> io::Result<bool> {
        let signal = self.tty.take_signal();
        let interrupted = signal == Some(SIGINT);
        if let Some(signal) = signal.filter(|_| !interrupted) {
            bu_sys::process::kill(std::process::id() as i32, signal)?
        }
        // What caught the signal gave the terminal back.
        self.tty.raw()?;
        Ok(interrupted)
    }
    /// Run something during which ^Z stops less as well.
    pub fn stoppable<T>(&self, run: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let mut ours = Sigaction::default();
        sigaction(SIGTSTP, Some(&Sigaction::default_action()), Some(&mut ours))?;
        let done = run();
        sigaction(SIGTSTP, Some(&ours), None)?;
        done
    }

    fn set_mouse(&mut self, on: bool) -> io::Result<()> {
        if self.mouse != on {
            self.mouse = on;
            let mut out = bu_sys::stdout();
            out.write_all(if on { MOUSE_ON } else { MOUSE_OFF })?;
            out.flush()?;
        }
        Ok(())
    }

    /// Whether less writes under what is on the terminal, as -X has it.
    pub fn inline(&self) -> bool {
        self.primary
    }

    /// Whether it still is what the options ask for.
    pub fn fits(&self, opt: &Options) -> bool {
        self.primary == opt.primary
    }

    pub fn repaint(&mut self) {
        if let Some(screen) = &mut self.screen {
            screen.invalidate()
        }
    }

    pub fn bell(&mut self, opt: &Options, boundary: bool) -> io::Result<()> {
        if boundary {
            // A key that repeats at the end of the text rings once a second.
            let again = self
                .rung
                .is_some_and(|at| at.elapsed() < Duration::from_secs(1));
            if again {
                return Ok(());
            }
            self.rung = Some(Instant::now());
        }
        let mut out = bu_sys::stdout();
        if opt.silent || boundary && opt.quiet {
            // XTerm Control Sequences, DECSCNM visual bell.
            if !opt.no_vbell {
                out.write_all(b"\x1b[?5h\x1b[?5l")?
            }
        } else {
            out.write_all(b"\x07")?
        }
        out.flush()
    }

    /// Go to the screen that less has for itself, unless it is there or -X
    /// keeps it off.
    pub fn open(&mut self, opt: &Options) -> io::Result<()> {
        if !self.primary && self.screen.is_none() {
            let out = Output {
                keypad: !opt.no_keypad,
                held: Vec::new(),
            };
            let screen = self.screen.insert(Screen::new(out, true)?);
            if !opt.no_keypad {
                screen.out().write_all(b"\x1b[?1h\x1b=")?
            }
            screen.out().flush()?;
        }
        self.set_mouse(opt.mouse != 0)
    }

    /// Show a message in the last row, and leave the others as they are: the
    /// file from before, what a command wrote under -X, or nothing.
    pub fn notice(&mut self, opt: &Options, text: &[u8]) -> io::Result<()> {
        self.open(opt)?;
        if self.screen.is_some() {
            write!(bu_sys::stdout(), "\x1b[{};1H", self.size().0)?;
        }
        self.drawn = true;
        self.say(text)
    }

    /// Show a message over the last row. A long one moves the rest up.
    pub fn tell(&mut self, opt: &Options, text: &[u8]) -> io::Result<()> {
        if let Some(screen) = &mut self.screen {
            screen.invalidate();
        }
        let mut rows = fold(&printable(text), self.size().1);
        self.raised += rows.len() - 1;
        dress(&mut rows, 0, &opt.style(b'E'));
        let mut out = bu_sys::stdout();
        out.write_all(b"\r\x1b[K")?;
        out.write_all(&rows.join(&b"\r\n"[..]))?;
        out.flush()
    }

    pub fn show(&mut self, opt: &Options, page: &Page, bottom: Bottom<'_>) -> io::Result<()> {
        let (rows, cols) = self.size();
        self.open(opt)?;
        let mut lines = page.rows.clone();
        if !page.short {
            lines.resize(rows.saturating_sub(1), opt.tilde())
        }
        if opt.redraw && !self.primary {
            self.redraw.clone_from(&lines)
        }
        self.raised = 0;
        let column = match bottom {
            Bottom::Typed(before, after) => {
                let (before, after) = (printable(before), printable(after));
                let (before, after) = fit(&before, &after, cols);
                lines.push([before, after].concat());
                bu_screen::columns(before)
            }
            Bottom::Prompt(text) | Bottom::Message(text) => {
                // What a filter says stands before the prompt.
                let (mark, text) = match text.strip_prefix(FILTERED) {
                    Some(rest) => (FILTERED, rest),
                    None => (b"".as_slice(), text),
                };
                let plain = text == b":" && !opt.use_color;
                let shown = [mark, &printable(text)].concat();
                let message = matches!(bottom, Bottom::Message(_));
                let style = opt.style(if message { b'E' } else { b'P' });
                let mut rows = if message {
                    fold(&shown, cols)
                } else {
                    vec![end_of(&shown, cols)]
                };
                let column = rows.last().map_or(0, |row| bu_screen::columns(row));
                if !plain {
                    dress(&mut rows, mark.len(), &style)
                }
                // A long one moves the text up.
                self.raised = (rows.len() - 1).min(lines.len());
                lines.drain(..self.raised);
                lines.append(&mut rows);
                column
            }
        };
        let column = (column + 1).min(cols);
        if let Some(screen) = &mut self.screen {
            if opt.clear || opt.charset.is_bytes() {
                screen.invalidate()
            }
            screen.draw_at(rows, cols, &lines, rows, column)?;
        } else {
            let mut out = bu_sys::stdout();
            if self.drawn {
                let up = self.height.min(rows).saturating_sub(1);
                out.write_all(b"\r")?;
                if up > 0 {
                    write!(out, "\x1b[{up}A")?;
                }
            }
            self.height = lines.len();
            for (i, line) in lines.iter().enumerate() {
                if i != 0 {
                    out.write_all(b"\r\n")?;
                }
                out.write_all(line)?;
                // After a full row, that would erase its last column.
                if bu_screen::columns(line) < cols {
                    out.write_all(b"\x1b[K")?;
                }
            }
            write!(out, "\x1b[{column}G")?;
            out.flush()?;
        }
        self.drawn = true;
        Ok(())
    }

    /// Show a message in the last row without drawing the rest again.
    pub fn say(&mut self, text: &[u8]) -> io::Result<()> {
        if let Some(screen) = &mut self.screen {
            screen.invalidate();
        }
        let mut out = bu_sys::stdout();
        out.write_all(b"\r\x1b[K\x1b[7m")?;
        out.write_all(&printable(text))?;
        out.write_all(b"\x1b[m")?;
        out.flush()
    }

    /// Ask something in the last row. A long question moves the text up.
    pub fn ask(&mut self, text: &[u8]) -> io::Result<()> {
        if let Some(screen) = &mut self.screen {
            screen.invalidate();
        }
        let mut out = bu_sys::stdout();
        out.write_all(b"\r\x1b[K")?;
        for (i, row) in fold(&printable(text), self.size().1).iter().enumerate() {
            if i > 0 {
                out.write_all(b"\r\n")?;
            }
            out.write_all(row)?;
        }
        out.flush()
    }

    pub fn prompt(&mut self, before: &[u8], after: &[u8]) -> io::Result<()> {
        // The line editor writes directly over the cached status row.
        if let Some(screen) = &mut self.screen {
            screen.invalidate();
        }
        let cols = self.size().1;
        let (before, after) = (printable(before), printable(after));
        let (before, after) = fit(&before, &after, cols);
        let mut out = bu_sys::stdout();
        out.write_all(b"\r\x1b[K")?;
        out.write_all(before)?;
        if !after.is_empty() {
            out.write_all(after)?;
            write!(out, "\x1b[{}D", bu_screen::columns(after))?;
        }
        out.flush()
    }
}
impl Drop for Display {
    fn drop(&mut self) {
        let _ = self.set_mouse(false);
        if !self.redraw.is_empty() {
            drop(self.screen.take());
            let mut out = bu_sys::stdout();
            for line in &self.redraw {
                let _ = out.write_all(line);
                let _ = out.write_all(b"\r\n");
            }
            let _ = out.flush();
        } else if self.drawn && self.screen.is_none() {
            let _ = self.prompt(b"", b"");
        }
    }
}
