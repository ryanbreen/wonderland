//! The terminal, and the window that a scan or an import has in it.
use crate::{
    export::VERSION,
    grid::{style, Grid, Role},
    options::{Scheme, View},
    text::{crop, size, visible, width},
    watch::{Pace, Stop, Watch},
};
use bu_screen::{Decoder, Input, InputMode, Key, Screen, Terminal};
use bu_sys::signal::{SIGHUP, SIGINT, SIGPIPE, SIGQUIT, SIGTERM};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    time::Duration,
};

/// The reference asks for this much. A smaller terminal shows only a warning.
const SMALLEST: (usize, usize) = (17, 60);

pub struct Ui {
    /// None while a shell has the terminal. It has to end before the settings come back.
    screen: Option<Screen<BufWriter<Box<dyn Write>>>>,
    /// Standard output is something else.
    direct: bool,
    tty: Terminal,
    keys: Decoder,
    pub rows: usize,
    pub columns: usize,
    any_size: bool,
    color: bool,
}

pub enum Got {
    Key(Key),
    /// The size of the terminal is another one, or what was on it is gone.
    Resize,
    Nothing,
}

impl Ui {
    /// With `direct`, the screen goes to the terminal itself, and not to standard output.
    pub fn open(scheme: Scheme, direct: bool) -> Result<Self, String> {
        let tty = Terminal::open_in(InputMode::Cbreak)
            .map_err(|e| format!("Error opening terminal: {}.", bu_diag::file_error(&e)))?;
        tty.end_on(&[SIGTERM, SIGINT, SIGQUIT, SIGHUP, SIGPIPE]);
        let (rows, columns) = tty.size();
        let mut ui = Self {
            screen: None,
            direct,
            tty,
            keys: Decoder::default(),
            rows,
            columns,
            any_size: false,
            color: scheme != Scheme::Off,
        };
        ui.enter()
            .map_err(|e| format!("Output error: {}.", bu_diag::file_error(&e)))?;
        Ok(ui)
    }
    fn enter(&mut self) -> io::Result<()> {
        let out: Box<dyn Write> = match self.direct {
            true => Box::new(File::options().write(true).open("/dev/tty")?),
            false => Box::new(io::stdout()),
        };
        let mut screen = Screen::new(BufWriter::new(out), self.color)?;
        screen.show_cursor(false)?;
        self.screen = Some(screen);
        Ok(())
    }

    pub fn is_small(&self) -> bool {
        !self.any_size && (self.rows < SMALLEST.0 || self.columns < SMALLEST.1)
    }
    pub fn take_any_size(&mut self) {
        self.any_size = true;
    }

    pub fn draw(&mut self, grid: &Grid) -> Result<(), Stop> {
        let lines = match self.is_small() {
            true => [
                "Warning: terminal too small,",
                " please either resize your terminal,",
                " press i to ignore, or press q to quit.",
            ]
            .map(|line| line.as_bytes()[..line.len().min(self.columns)].to_vec())
            .to_vec(),
            false => grid.to_lines(),
        };
        match &mut self.screen {
            Some(screen) => {
                let (row, column) = grid.cursor;
                // It is not shown, but a screen reader or a magnifier follows it.
                screen
                    .draw_at(self.rows, self.columns, &lines, row, column)
                    .map_err(Stop::Terminal)
            }
            None => Ok(()),
        }
    }

    /// Wait for a key, at most so long.
    pub fn read(&mut self, timeout: Duration) -> Result<Got, Stop> {
        match self
            .keys
            .read(&mut self.tty, timeout)
            .map_err(Stop::Terminal)?
        {
            Input::Key(Key::Byte(12)) => Ok(self.start_again()),
            Input::Key(key) => Ok(Got::Key(key)),
            Input::Resize => Ok(self.start_again()),
            Input::Suspend => {
                if let Some(screen) = &mut self.screen {
                    screen.suspend(&self.tty, false).map_err(Stop::Terminal)?;
                }
                Ok(self.start_again())
            }
            Input::Signal(_) => Err(Stop::Signal),
            Input::Eof => Err(Stop::Terminal(io::ErrorKind::UnexpectedEof.into())),
            Input::Timeout => Ok(Got::Nothing),
        }
    }
    fn start_again(&mut self) -> Got {
        (self.rows, self.columns) = self.tty.size();
        if let Some(screen) = &mut self.screen {
            screen.invalidate();
        }
        Got::Resize
    }

    /// Give the terminal to somebody else for as long as this runs. A text that it returns stays
    /// there until a key is pressed.
    pub fn lend(&mut self, run: impl FnOnce() -> Option<String>) -> Result<(), Stop> {
        drop(self.screen.take());
        self.tty.restore().map_err(Stop::Terminal)?;
        let said = run();
        // The interrupts were for the other one.
        if self
            .tty
            .take_signal()
            .is_some_and(|s| ![SIGINT, SIGQUIT].contains(&s))
        {
            return Err(Stop::Signal);
        }
        self.tty.raw().map_err(Stop::Terminal)?;
        if let Some(text) = said {
            let mut out = io::stdout();
            let text = format!("{text}\r\n\r\nPress any key to continue.");
            let wrote = out.write_all(text.as_bytes()).and_then(|()| out.flush());
            wrote.map_err(Stop::Terminal)?;
            while !matches!(self.read(Duration::MAX)?, Got::Key(_)) {}
            let _ = out.write_all(b"\r\n");
        }
        self.enter().map_err(Stop::Terminal)?;
        self.start_again();
        Ok(())
    }
}

/// The first row, and the line below it. `mark` stands at the right end.
pub fn header(grid: &mut Grid, scheme: Scheme, mark: &str) {
    let bar = style(scheme, Role::Bar, false);
    grid.fill(0, 0, grid.columns, bar);
    let text = format!("ncdu {VERSION} ~ Use the arrow keys to navigate, press ");
    let at = grid.put(0, 0, Role::Bar, &text);
    let at = grid.put(0, at, Role::BarKey, "?");
    grid.put(0, at, Role::Bar, " for help");
    if !mark.is_empty() {
        grid.put(0, grid.columns.saturating_sub(width(mark)), Role::Bar, mark);
    }
    grid.put(1, 0, Role::Text, &"-".repeat(grid.columns));
}

/// The screen when nothing was read yet.
pub fn empty(ui: &Ui, view: &View, mark: &str) -> Grid {
    let mut grid = Grid::new(ui.rows, ui.columns, view.scheme);
    header(&mut grid, view.scheme, mark);
    let last = ui.rows.saturating_sub(1);
    grid.fill(last, 0, ui.columns, style(view.scheme, Role::Bar, false));
    grid.put(last, 0, Role::Bar, " No items to display.");
    grid
}

/// The window that says why a folder or an export cannot be read.
pub fn lost(grid: &mut Grid, path: &[u8], reason: &str) {
    let columns = grid.columns.saturating_sub(5);
    let (top, left) = grid.window(7, columns, "Error!");
    let at = grid.put(top + 2, left + 2, Role::Bold, "Error:");
    let at = grid.put(top + 2, at, Role::Text, " could not open ");
    let path = crop(&visible(path, 0), columns.saturating_sub(26));
    grid.put(top + 2, at, Role::Text, &path);
    let reason = crop(reason, columns.saturating_sub(6));
    grid.put(top + 3, left + 4, Role::Text, &reason);
    let end = (left + columns).saturating_sub(30);
    grid.put(top + 5, end, Role::Text, "press any key to continue...");
}

/// `-2`: how far a scan or an import is.
pub struct Progress<'a> {
    pub ui: &'a mut Ui,
    view: &'a View,
    title: &'static str,
    /// The corner of the first row.
    mark: &'static str,
    /// An export shows no size.
    with_size: bool,
    pace: Pace,
    slow: bool,
    ticks: usize,
    asking: bool,
    lost: Option<Vec<u8>>,
}
impl<'a> Progress<'a> {
    pub fn new(ui: &'a mut Ui, view: &'a View, import: bool, with_size: bool, slow: bool) -> Self {
        let (title, mark) = match import {
            true => ("Loading...", "[imported]"),
            false => ("Scanning...", ""),
        };
        Self {
            ui,
            view,
            title,
            mark,
            with_size,
            pace: Pace::new(false),
            slow,
            ticks: 0,
            asking: false,
            lost: None,
        }
    }

    fn draw(&mut self, path: &[u8]) -> Result<(), Stop> {
        let mut grid = empty(self.ui, self.view, self.mark);
        let columns = self.ui.columns.saturating_sub(5);
        let (top, left) = grid.window(10, columns, self.title);
        let at = grid.put(top + 2, left + 2, Role::Text, "Total items: ");
        let at = grid.put(
            top + 2,
            at,
            Role::Number,
            &format!("{:<8}", self.pace.items),
        );
        if self.with_size {
            let (number, unit) = size(self.pace.disk, self.view.si);
            let at = grid.put(top + 2, at, Role::Text, " size: ");
            let at = grid.put(top + 2, at, Role::Number, &number);
            grid.put(top + 2, at, Role::Text, &unit);
        }
        let text = |path: &[u8], taken| crop(&visible(path, 0), columns.saturating_sub(taken));
        let at = grid.put(top + 3, left + 2, Role::Text, "Current item: ");
        grid.put(top + 3, at, Role::Text, &text(path, 18));
        if let Some(path) = &self.lost {
            let at = grid.put(top + 5, left + 2, Role::Bold, "Warning:");
            let at = grid.put(top + 5, at, Role::Text, " error scanning ");
            grid.put(top + 5, at, Role::Text, &text(path, 28));
            grid.put(
                top + 6,
                left + 3,
                Role::Text,
                "some directory sizes may not be correct",
            );
        }
        // The title is written letter by letter, and then taken away in the same way.
        let (step, length) = (self.ticks % (2 * self.title.len()), self.title.len());
        let from = (step + 1).saturating_sub(length);
        grid.put(
            top + 8,
            left + 3 + from,
            Role::Text,
            &self.title[from..(step + 1).min(length)],
        );
        let (key, rest) = match self.asking {
            true => ("y", " to confirm abort"),
            false => ("q", " to abort"),
        };
        let end = (left + columns).saturating_sub(9 + rest.len());
        let at = grid.put(top + 8, end, Role::Text, "Press ");
        let at = grid.put(top + 8, at, Role::Key, key);
        grid.put(top + 8, at, Role::Text, rest);
        self.ui.draw(&grid)
    }

    /// Look for keys, and show how far it is.
    fn tick(&mut self, path: &[u8]) -> Result<(), Stop> {
        let mut again = false;
        loop {
            match self.ui.read(Duration::ZERO)? {
                Got::Nothing => break,
                Got::Resize => (),
                Got::Key(Key::Byte(b'i')) if self.ui.is_small() => self.ui.take_any_size(),
                Got::Key(Key::Byte(b'q')) if !self.view.ask_quit || self.ui.is_small() => {
                    return Err(Stop::Quit);
                }
                Got::Key(Key::Byte(b'q')) => self.asking = true,
                Got::Key(Key::Byte(b'y')) if self.asking => return Err(Stop::Quit),
                Got::Key(_) => self.asking = false,
            }
            again = true;
        }
        if again || !self.slow || self.ticks % 20 == 0 {
            self.draw(path)?;
        }
        self.ticks += 1;
        Ok(())
    }

    /// Say why it cannot go on, until a key is pressed.
    pub fn failed(&mut self, path: &[u8], reason: &str) -> Result<(), Stop> {
        loop {
            let mut grid = empty(self.ui, self.view, self.mark);
            lost(&mut grid, path, reason);
            self.ui.draw(&grid)?;
            if let Got::Key(_) = self.ui.read(Duration::MAX)? {
                return Ok(());
            }
        }
    }
}
impl Watch for Progress<'_> {
    fn found(&mut self, path: &[u8], disk: u64) -> Result<(), Stop> {
        match self.pace.count(disk) {
            true => self.tick(path),
            false => Ok(()),
        }
    }
    fn failed(&mut self, path: &[u8]) {
        self.lost = Some(path.to_owned());
    }
}
