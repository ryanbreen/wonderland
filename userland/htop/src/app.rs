//! The program while it runs: what it shows, and what each key and the mouse do.
use crate::{
    cells::{Grid, Line, Painter, Terminal as Features},
    fields::{View, Widths},
    keys::Finder,
    list::{Row, Selection},
    meters::{self, Header, History},
    number::Colors,
    panel::{self, Place, Rect},
    process::{same_start, Needs, Scan, Table, Task},
    screens::Trace,
    settings::{Opt, Settings, LAYOUTS},
    system::System,
    theme::{El, Theme},
};
use bu_proc::Proc;
use bu_screen::{Decoder, Input, InputMode, Key, Terminal};
use bu_time::Zone;
use std::{
    io::{self, IsTerminal, Write},
    os::fd::AsFd,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Why it ends.
pub enum End {
    Quit,
    Signal(i32),
    Failed(io::Error),
}
impl From<io::Error> for End {
    fn from(e: io::Error) -> Self {
        Self::Failed(e)
    }
}

pub enum Event {
    Key(Key),
    /// A row and a column.
    Click(usize, usize),
    Wheel(bool),
    /// There is something else to draw.
    Redraw,
}

/// The labels at the bottom: a key, and what it does.
pub type Bar<'a> = &'a [(&'a str, &'a str)];
pub const MAIN_BAR: [(&str, &str); 10] = [
    ("F1", "Help  "),
    ("F2", "Setup "),
    ("F3", "Search"),
    ("F4", "Filter"),
    ("F5", "Tree  "),
    ("F6", "SortBy"),
    ("F7", "Nice -"),
    ("F8", "Nice +"),
    ("F9", "Kill  "),
    ("F10", "Quit  "),
];
pub const SEARCH_BAR: [(&str, &str); 4] = [
    ("F3", "Next  "),
    ("S-F3", "Prev   "),
    ("Esc", "Cancel "),
    ("  ", " Search: "),
];
pub const FILTER_BAR: [(&str, &str); 3] =
    [("Enter", "Done  "), ("Esc", "Clear "), ("  ", " Filter: ")];

/// What the command line asks for beyond the settings.
#[derive(Default)]
pub struct Asked {
    pub readonly: bool,
    pub iterations: Option<u64>,
    pub selection: Selection,
    pub no_unicode: bool,
    pub no_color: bool,
}

/// Why a command does nothing with the files of HTOP_ROOT.
pub const SAVED: &str = "HTOP_ROOT names saved processes: what acts on a process is off.";

pub struct App {
    pub settings: Settings,
    pub theme: Theme,
    pub readonly: bool,
    pub ascii: bool,
    pub grid: Grid,
    pub table: Table,
    pub system: System,
    pub proc: Proc,
    pub selection: Selection,
    history: History,
    pub names: bu_proc::Names,
    zone: Zone,
    host: String,
    about: String,
    pid_width: usize,
    user: u32,
    painter: Painter,
    colors: u16,
    /// Whether the cursor is shown, as it is where text is typed.
    cursor: bool,
    out: Vec<u8>,
    tty: Terminal,
    keys: Decoder,
    start: Instant,
    /// When the processes are read again.
    pub next: Instant,
    /// While a page hides the list nothing is read, and what is on it is drawn this often.
    pub still: Option<Duration>,
    /// Frames that are still to be shown, where the command line has a limit.
    left: Option<u64>,
    pub rows: Vec<Row>,
    pub place: Place,
    /// The process that the bar stays on.
    pub following: Option<u32>,
    /// Whether that process, or the last tagged one, has ended or left the list. The one under
    /// the bar by now gets no command until the user moves the bar.
    pub lost: bool,
    /// Whether the files of HTOP_ROOT are shown, whose IDs are not those of processes here.
    pub saved: bool,
    /// Whether the last row says so, until the next key.
    pub note: bool,
    /// strace at work, while its page is open.
    pub trace: Option<Trace>,
    pub finder: Finder,
    /// Whether the bar shows what a search has found, until the next key.
    pub marked: bool,
    pub paused: bool,
    pub no_meters: bool,
    /// Whether the last row has labels also where the settings hide them.
    pub with_bar: bool,
    /// Whether Esc was the last key, which hides the bar on the list, and can hide the labels.
    pub bar_hidden: bool,
    /// The number that the digits typed so far make.
    pub number: u32,
    /// The signal that was sent last.
    pub signal: i32,
    /// Whether the graphs get another value.
    sample: bool,
    /// Ticks that one processor had since the processes were read, also while they are paused.
    ticks: f64,
    /// What was read of the processes beyond their records.
    known: Needs,
}

fn whole(place: &str) -> Option<String> {
    let text = std::fs::read(place).ok()?;
    Some(String::from_utf8_lossy(text.trim_ascii()).into_owned())
}

/// What begins or ends a second screen, which leaves the first one as it was. Some terminals,
/// such as Linux's console, have only one, and the last picture stays there.
fn screen_of_its_own(begin: bool) -> &'static [u8] {
    let term = std::env::var("TERM").unwrap_or_default();
    let (code, usual): (_, &[u8]) = match begin {
        true => ("smcup", b"\x1b[?1049h"),
        false => ("rmcup", b"\x1b[?1049l"),
    };
    bu_screen::template(&term, code, usual).unwrap_or_default()
}

/// What gives the mouse, the cursor, and the first screen back.
fn ending(row: usize) -> Vec<u8> {
    let mut out = format!("\x1b[?1006l\x1b[?1000l\x1b[m\x1b[{row};1H\x1b[K\x1b[?1l\x1b[?25h");
    out.push_str(&String::from_utf8_lossy(screen_of_its_own(false)));
    out.push('\r');
    out.into()
}

/// A panic ends a release build where it stands, so nothing else gives the terminal back.
fn restore_on_panic() {
    let settings = bu_sys::terminal_attributes(io::stdin().as_fd());
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut out = io::stdout();
        // The cursor goes no further than to the last row.
        let _ = out.write_all(&ending(999)).and_then(|_| out.flush());
        if let Ok(settings) = &settings {
            let now = bu_sys::terminal::TCSANOW;
            let _ = bu_sys::set_terminal_attributes(io::stdin().as_fd(), now, settings);
        }
        usual(info);
    }));
}

/// The system in words, as uname(2) and os-release(5) name it.
fn about() -> (String, String) {
    let fields = bu_sys::system_fields().unwrap_or_default();
    let [system, host, release, _, machine, _] = fields.map(|f| f.to_string_lossy().into_owned());
    let mut about = format!("{system} {release} [{machine}]");
    let file = whole("/etc/os-release").or_else(|| whole("/usr/lib/os-release"));
    let name = file
        .as_deref()
        .unwrap_or_default()
        .lines()
        .find_map(|line| {
            let value = line.strip_prefix("PRETTY_NAME=")?;
            Some(value.trim_matches(['"', '\'']))
        });
    if let Some(name) = name {
        about += &format!(" @ {name}");
    }
    (host, about)
}

impl App {
    pub fn new(proc: Proc, system: System, settings: Settings, asked: Asked) -> io::Result<Self> {
        let term = std::env::var("TERM").unwrap_or_default();
        let entry = bu_screen::entry(&term);
        let mut colors = entry.as_ref().map_or(8, |e| e.colors);
        if asked.no_color {
            colors = 0;
        }
        let ascii =
            asked.no_unicode || !(bu_bytes::Charset::of_locale() == bu_bytes::Charset::Utf8);
        restore_on_panic();
        let tty = Terminal::open_in(InputMode::Stream)?;
        tty.end_on(&[
            bu_sys::signal::SIGTERM,
            bu_sys::signal::SIGINT,
            bu_sys::signal::SIGQUIT,
            bu_sys::signal::SIGHUP,
            bu_sys::signal::SIGPIPE,
        ]);
        let (rows, cols) = tty.size();

        let features = Features {
            colors,
            dims: entry.as_ref().is_none_or(|e| e.colors > 0),
            repeats: term.starts_with("xterm") || term.starts_with("tmux"),
            erases_in_color: !term.starts_with("screen") && !term.starts_with("tmux"),
        };
        let theme = Theme::new(settings.get(Opt::ColorScheme) as usize, colors);
        let (host, about) = about();
        let names = proc.names(false);
        let largest = proc.read("sys/kernel/pid_max").unwrap_or_default();
        let digits = largest.trim_ascii().len();
        let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
        let mouse = settings.on(Opt::EnableMouse);
        let now = Instant::now();
        let mut finder = Finder::default();
        finder.filter.clone_from(&asked.selection.filter);
        let mut app = Self {
            grid: Grid::new(rows, cols, theme.get(El::Screen)),
            theme,
            settings,
            readonly: asked.readonly,
            ascii,
            table: Table::default(),
            system,
            user: crate::process::own_user(&proc),
            saved: crate::process::is_saved(&proc),
            note: false,
            proc,
            selection: asked.selection,
            history: History::default(),
            names,
            zone,
            host,
            about,
            pid_width: digits.max(5),
            painter: Painter::new(features),
            colors,
            out: Vec::new(),
            tty,
            keys: Decoder::whole(),
            start: now,
            next: now,
            still: None,
            // The first one is there from the start.
            left: asked.iterations.map(|n| n - 1),
            rows: Vec::new(),
            place: Place::default(),
            following: None,
            lost: false,
            trace: None,
            finder,
            marked: false,
            paused: false,
            no_meters: false,
            cursor: false,
            with_bar: false,
            bar_hidden: false,
            number: 0,
            signal: bu_sys::signal::SIGTERM,
            sample: false,
            ticks: 0.,
            known: Needs::default(),
        };
        app.open(mouse)?;
        Ok(app)
    }

    /// Put the terminal into the state that the screen needs.
    fn open(&mut self, mouse: bool) -> io::Result<()> {
        let full = self.colors > 0
            || bu_screen::entry(&std::env::var("TERM").unwrap_or_default())
                .is_some_and(|e| e.colors > 0);
        self.out.extend_from_slice(screen_of_its_own(true));
        self.out
            .extend_from_slice(b"\x1b[?1h\x1b[?25l\x1b[H\x1b[2J");
        if mouse && full {
            self.out.extend_from_slice(b"\x1b[?1000h\x1b[?1006h");
        }
        self.painter.forget();
        self.cursor = false;
        self.flush()
    }
    /// Take the clicks of the mouse, or leave them to the terminal.
    pub fn set_mouse(&mut self, on: bool) {
        self.out.extend_from_slice(match on {
            true => b"\x1b[?1000h\x1b[?1006h",
            false => b"\x1b[?1006l\x1b[?1000l",
        });
    }
    /// Take the color scheme of the settings.
    pub fn restyle(&mut self) {
        self.theme = Theme::new(self.settings.get(Opt::ColorScheme) as usize, self.colors);
    }
    fn flush(&mut self) -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(&self.out)?;
        self.out.clear();
        out.flush()
    }
    pub fn close(&mut self) {
        self.out = ending(self.grid.rows);
        let _ = self.flush();
        let _ = self.tty.restore();
    }

    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// Read the system and the processes.
    pub fn refresh(&mut self) {
        let now = self.now();
        let mut sources = Vec::new();
        for meter in self.settings.header.iter().flatten() {
            for source in meters::sources(&meter.name, &self.settings) {
                if !sources.contains(&source) {
                    sources.push(source);
                }
            }
        }
        self.system.read(&self.proc, &sources, now);
        self.ticks += self.system.elapsed;
        if self.paused {
            return;
        }
        let bar = self.following.and_then(|pid| self.table.tasks.get(&pid));
        let bar = bar.map(|task| (task.pid, task.start()));
        let tagged = |table: &Table| table.tasks.values().any(|t| t.tagged);
        let had_tags = tagged(&self.table);
        self.read_processes();
        let ended = bar.is_some_and(|(pid, start)| {
            let task = self.table.tasks.get(&pid).filter(|t| t.gone.is_none());
            !task.is_some_and(|t| same_start(t.start(), start))
        });
        if ended {
            self.following = None;
        }
        self.lost |= ended || had_tags && !tagged(&self.table);
        self.arrange();
    }
    fn read_processes(&mut self) {
        let how = self.how();
        self.table.read(&self.proc, &how);
        self.ticks = 0.;
        self.known = how.needs;
    }
    /// What a look at the processes needs.
    fn how(&self) -> Scan {
        let now = self.now();
        let on = |option| self.settings.on(option);
        Scan {
            threads: !on(Opt::HideUserThreads),
            no_containers: on(Opt::HideInContainer),
            needs: self.needs(),
            ticks: self.ticks,
            limit: 100. * self.system.processors() as f32,
            now,
            linger: on(Opt::HighlightChanges)
                .then(|| self.settings.get(Opt::HighlightDelay).into()),
            names: on(Opt::UpdateProcessNames),
            libraries: on(Opt::HighlightDeletedExe),
        }
    }
    fn needs(&self) -> Needs {
        let screen = self.settings.screen();
        // The list can be sorted by a column that it does not show.
        let columns = screen.columns.iter().copied();
        Needs::of(
            columns.chain([screen.order().0]),
            self.settings.on(Opt::HideInContainer),
            self.settings
                .header
                .iter()
                .flatten()
                .any(|m| m.name == "GPU"),
        )
    }
    /// After the columns have changed, or what is hidden.
    pub fn complete(&mut self) {
        let needs = self.needs();
        let now = self.now();
        self.table.complete(&self.proc, needs, now);
        self.known = needs;
        self.arrange();
    }
    /// After the list is sorted by another column.
    pub fn reorder(&mut self) {
        if self.known == self.needs() {
            self.arrange();
        } else {
            self.complete();
        }
    }

    pub fn view(&self) -> View<'_> {
        let settings = &self.settings;
        let columns = &settings.screen().columns;
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        View {
            theme: &self.theme,
            settings,
            colors: Colors::new(&self.theme, settings.on(Opt::HighlightMegabytes)),
            names: &self.names,
            user: self.user,
            pid_width: self.pid_width,
            memory: self.system.memory.total,
            processors: self.system.processors(),
            now: since.as_secs_f64(),
            boot: self.system.boot,
            zone: &self.zone,
            widths: Widths::of(columns, self.table.tasks.values()),
            ascii: self.ascii,
        }
    }

    /// Put the rows in order again.
    pub fn arrange(&mut self) {
        let rows = self
            .selection
            .rows(&self.table, &self.view(), self.settings.screen());
        self.rows = rows;
        if let Some(pid) = self.following {
            match self.rows.iter().position(|r| r.pid == pid) {
                // It stays at the same height on the screen.
                Some(n) => {
                    let above = self.place.selected.saturating_sub(self.place.top);
                    (self.place.selected, self.place.top) = (n, n.saturating_sub(above));
                }
                None => (self.following, self.lost) = (None, true),
            }
        }
    }

    pub fn selected(&self) -> Option<&Task> {
        self.table
            .tasks
            .get(&self.rows.get(self.place.selected)?.pid)
    }

    fn wait_again(&mut self) {
        let delay = self.settings.get(Opt::Delay).max(1) as u64;
        self.next = Instant::now() + Duration::from_millis(100 * delay);
    }
    /// One refresh less to go, if there is a limit.
    pub fn counted(&mut self) {
        self.left = self.left.map(|left| left.saturating_sub(1));
    }
    /// The next thing that happens. Between two of them the screen is kept up to date.
    pub fn event(&mut self) -> Result<Event, End> {
        if self.left == Some(0) {
            return Err(End::Quit);
        }
        loop {
            let wait = self.next.saturating_duration_since(Instant::now());
            let wait = self.still.unwrap_or(wait);
            match self.keys.read(&mut self.tty, wait)? {
                Input::Timeout if self.still.is_some() => return Ok(Event::Redraw),
                Input::Timeout => {
                    self.wait_again();
                    self.counted();
                    self.refresh();
                    self.sample = true;
                    return Ok(Event::Redraw);
                }
                Input::Resize => {
                    let (rows, cols) = self.tty.window();
                    self.grid = Grid::new(rows, cols, self.theme.get(El::Screen));
                    self.painter.forget();
                    return Ok(Event::Redraw);
                }
                Input::Suspend => {
                    self.close();
                    // A process that is traced would wait until somebody reads on.
                    self.trace = None;
                    self.tty.suspend()?;
                    let mouse = self.settings.on(Opt::EnableMouse);
                    self.open(mouse)?;
                    return Ok(Event::Redraw);
                }
                Input::Signal(signal) => return Err(End::Signal(signal)),
                // The terminal is gone, or a pipe has no more keys.
                Input::Eof if io::stdin().is_terminal() => {
                    return Err(End::Signal(bu_sys::signal::SIGHUP))
                }
                Input::Eof => return Err(End::Quit),
                Input::Key(Key::Unknown(bytes)) => {
                    if let Some(event) = mouse(&bytes) {
                        return Ok(event);
                    }
                }
                Input::Key(key) => return Ok(Event::Key(key)),
            }
        }
    }

    /// Send what differs from the last picture. `cursor` is where text is typed.
    pub fn paint(&mut self, cursor: Option<(usize, usize)>) -> Result<(), End> {
        self.painter.paint(&self.grid, &mut self.out);
        if let Some((row, col)) = cursor {
            self.painter.cursor(row, col, &self.grid, &mut self.out);
        }
        if self.cursor != cursor.is_some() {
            self.cursor = cursor.is_some();
            self.out.extend_from_slice(match self.cursor {
                true => b"\x1b[?25h",
                false => b"\x1b[?25l",
            });
        }
        Ok(self.flush()?)
    }

    /// The rows of the header, with the blank ones around it.
    pub fn header_rows(&self) -> usize {
        if self.no_meters {
            return 0;
        }
        let header = self.header();
        let rows = |column: &Vec<crate::settings::Meter>| -> usize {
            column.iter().map(|m| header.height(&m.name, m.mode)).sum()
        };
        let most = self.settings.header.iter().map(rows).max().unwrap_or(0);
        most + if self.settings.on(Opt::HeaderMargin) {
            2
        } else {
            0
        }
    }
    fn header(&self) -> Header<'_> {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Header {
            system: &self.system,
            settings: &self.settings,
            theme: &self.theme,
            counts: self.table.counts,
            engines: &self.table.engines,
            span: self.table.span,
            zone: &self.zone,
            now: since.as_secs() as i64,
            host: &self.host,
            about: &self.about,
            ascii: self.ascii,
        }
    }

    /// Draw the meters, and give the row below them.
    pub fn draw_header(&mut self) -> usize {
        let (screen, rows) = (self.theme.get(El::Screen), self.header_rows());
        let mut grid = std::mem::replace(&mut self.grid, Grid::new(0, 0, screen));
        let mut history = std::mem::take(&mut self.history);
        grid.clear(screen);
        if rows > 0 {
            let margin = if self.settings.on(Opt::HeaderMargin) {
                2
            } else {
                0
            };
            let columns = &self.settings.header;
            let room = grid.cols.saturating_sub(2 * margin + columns.len() - 1);
            // What the columns lose by rounding goes to the one that makes it whole. Debian's
            // has the same widths with numbers of this size.
            let (mut col, mut lost) = (margin, 0f32);
            let header = self.header();
            // Text can go on over the columns beside it that have nothing in its row.
            let mut taken = vec![Vec::new(); columns.len()];
            let mut places = Vec::new();
            for (n, share) in LAYOUTS[self.settings.layout].1.iter().enumerate() {
                let exact = room as f32 * f32::from(*share) / 100.;
                let mut width = exact as usize;
                lost += exact.fract();
                if lost >= 1. {
                    lost -= 1.;
                    width += 1;
                }
                places.push((col, width));
                col += width + 1;
                for meter in &columns[n] {
                    let height = header.height(&meter.name, meter.mode);
                    let blank = meter.name == "Blank";
                    taken[n].extend(std::iter::repeat_n(!blank, height));
                }
            }
            let mut key = 0;
            for (n, column) in columns.iter().enumerate() {
                let mut row = margin.min(1);
                for meter in column {
                    let height = header.height(&meter.name, meter.mode);
                    let (col, width) = places[n];
                    let line = row - margin.min(1);
                    let free = |n: &usize| !taken[*n].get(line).copied().unwrap_or(false);
                    let last = (n + 1..columns.len()).take_while(free).last().unwrap_or(n);
                    let end = places[last].0 + places[last].1;
                    header.draw(
                        &mut grid,
                        &mut history,
                        (row, col),
                        (width, end),
                        (&meter.name, meter.mode),
                        key,
                        self.sample,
                    );
                    row += height;
                    key += 1;
                }
            }
        }
        self.sample = false;
        (self.grid, self.history) = (grid, history);
        rows
    }

    /// The labels at the bottom, and the column after them.
    pub fn draw_bar(&mut self, bar: Bar) -> usize {
        let Some(row) = self.grid.rows.checked_sub(1) else {
            return 0;
        };
        let (key, label) = (
            self.theme.get(El::FunctionKey),
            self.theme.get(El::FunctionBar),
        );
        let end = self.grid.cols;
        self.grid.fill(row, 0, end, ' ', self.theme.get(El::Screen));
        bar.iter().fold(0, |col, (name, text)| {
            let col = self.grid.text(row, col, end, name, key);
            self.grid.text(row, col, end, text, label)
        })
    }
    /// What is after the labels.
    pub fn end_bar(&mut self, col: usize) {
        let look = self.theme.get(El::FunctionBar);
        self.grid.fill(
            self.grid.rows.saturating_sub(1),
            col,
            self.grid.cols,
            ' ',
            look,
        );
    }

    pub fn bar_shown(&self) -> bool {
        if self.with_bar || self.note || self.finder.typing.is_some() {
            return true;
        }
        match self.settings.get(Opt::HideFunctionBar) {
            0 => true,
            1 => !self.bar_hidden,
            _ => false,
        }
    }

    /// The tabs of the screens, or of the setup.
    pub fn draw_tabs(&mut self, row: usize, names: &[String], active: usize) {
        let end = self.grid.cols;
        let mut col = 2;
        for (n, name) in names.iter().enumerate() {
            let (border, text) = match n == active {
                true => (El::TabOnBorder, El::TabOn),
                false => (El::TabOffBorder, El::TabOff),
            };
            let (border, text) = (self.theme.get(border), self.theme.get(text));
            col = self.grid.put(row, col, end, '[', border);
            col = self.grid.text(row, col, end, name, text);
            col = self.grid.put(row, col, end, ']', border);
            col += 1;
        }
    }

    pub fn tabs_shown(&self) -> bool {
        self.settings.on(Opt::ScreenTabs) && !self.no_meters
    }

    /// The place of the list, with its titles, when a menu takes `side` columns beside it.
    pub fn list_rect(&self, side: usize) -> Rect {
        let row = self.header_rows() + usize::from(self.tabs_shown());
        let bottom = self.grid.rows.saturating_sub(usize::from(self.bar_shown()));
        Rect {
            row,
            col: side,
            rows: bottom.saturating_sub(row),
            cols: self.grid.cols.saturating_sub(side),
        }
    }

    /// Draw the header and the list. A menu beside it has the focus.
    pub fn draw_list(&mut self, side: usize) {
        let top = self.draw_header();
        if self.tabs_shown() {
            let names: Vec<_> = self
                .settings
                .screens
                .iter()
                .map(|s| s.name.clone())
                .collect();
            self.draw_tabs(top, &names, self.settings.active);
        }
        let rect = self.list_rect(side);
        if rect.rows == 0 {
            return;
        }
        let rows = rect.rows - 1;
        self.place.fit(self.rows.len(), rows);
        let mut grid = std::mem::replace(&mut self.grid, Grid::new(0, 0, crate::cells::NORMAL));
        let view = self.view();
        let screen = self.settings.screen();
        let title = self.titles(&view);
        let look = self.theme.get(El::Header);
        let col = grid.line(rect.row, rect.col, grid.cols, &title, self.place.left);
        grid.fill(rect.row, col, grid.cols, ' ', look);
        let found = self.finder.typing.is_some() && self.finder.found;
        let bar = if side > 0 {
            El::Unfocused
        } else if self.following.is_some() || self.marked || found {
            El::Followed
        } else {
            El::Selected
        };
        let now = self.now();
        let mark = self.settings.on(Opt::HighlightChanges);
        let recent = f64::from(self.settings.get(Opt::HighlightDelay));
        for (n, item) in self.rows.iter().enumerate().skip(self.place.top).take(rows) {
            let Some(task) = self.table.tasks.get(&item.pid) else {
                continue;
            };
            let mut line = Line::default();
            for &column in &screen.columns {
                view.value(&mut line, column, task, &item.guide);
            }
            let whole = line.0.len();
            let foreign = self.settings.on(Opt::ShadowOtherUsers) && task.uid != self.user;
            let look = if task.tagged {
                Some(El::Tagged)
            } else if mark && task.gone.is_some() {
                Some(El::Gone)
            } else if mark && now - task.born < recent {
                Some(El::New)
            } else {
                foreign.then_some(El::Shadow)
            };
            if let Some(look) = look {
                line.paint(0, whole, self.theme.get(look));
            }
            let bar = match look {
                _ if n == self.place.selected && !(self.bar_hidden && side == 0) => {
                    Some(self.theme.get(bar))
                }
                Some(look @ (El::New | El::Gone)) => Some(self.theme.get(look)),
                _ => None,
            };
            panel::row(
                &mut grid,
                rect.row + 1 + n - self.place.top,
                rect,
                &line,
                self.place.left,
                bar,
            );
        }
        self.grid = grid;
    }

    /// The titles of the columns. That of the order is marked.
    fn titles(&self, view: &View) -> Line {
        let screen = self.settings.screen();
        let (sorted, largest_first) = screen.order();
        let plain = self.theme.get(El::Header);
        let marked = self.theme.get(El::SortColumn);
        let mut line = Line::default();
        for &column in &screen.columns {
            let title = view.title(column);
            if column != sorted {
                line.push(&title, plain);
                continue;
            }
            let sign = match (largest_first, self.ascii) {
                (true, false) => "\u{25bd}",
                (false, false) => "\u{25b3}",
                (true, true) => "-",
                (false, true) => "+",
            };
            // The order by number is not the one that a user chose for the tree.
            let named = match screen.tree && screen.tree_by_pid && screen.tree_sort != column {
                true => plain,
                false => marked,
            };
            match title.strip_suffix(' ') {
                Some(name) => {
                    line.push(name, named);
                    line.push(sign, marked);
                }
                None => line.push(&title, named),
            }
        }
        line
    }

    fn draw(&mut self) -> Result<(), End> {
        self.draw_list(0);
        let finder = std::mem::take(&mut self.finder);
        let cursor = self.draw_typed(&finder);
        self.finder = finder;
        if cursor.is_none() && self.bar_shown() {
            let mut bar = MAIN_BAR;
            if self.settings.screen().tree {
                bar[4].1 = "List  ";
            }
            if !self.selection.filter.is_empty() {
                bar[3].1 = "FILTER";
            }
            if self.readonly {
                bar[6..9].iter_mut().for_each(|key| key.1 = "      ");
            }
            let col = match self.note {
                true => self.draw_bar(&[("", SAVED)]),
                false => self.draw_bar(&bar),
            };
            self.end_bar(col);
            if self.paused {
                let row = self.grid.rows.saturating_sub(1);
                let look = crate::cells::Style {
                    bg: self.theme.get(El::FunctionBar).bg,
                    ..self.theme.get(El::Paused)
                };
                self.grid.text(row, col + 1, self.grid.cols, "PAUSED", look);
            }
        }
        self.paint(cursor)
    }
    /// Draw all of the screen again, in case something else wrote on it.
    pub fn redraw(&mut self) {
        self.painter.forget();
    }
    /// The sound of the terminal, for what could not be done.
    pub fn bell(&mut self) {
        self.out.push(0x07);
    }

    pub fn run(&mut self) -> Result<(), End> {
        // A first look only gives the counters that the next one is measured from.
        self.system.read(&self.proc, &[], 0.);
        self.read_processes();
        std::thread::sleep(Duration::from_millis(75));
        self.refresh();
        self.sample = true;
        self.wait_again();
        self.draw()?;
        loop {
            match self.event()? {
                Event::Key(key) => self.key(key)?,
                Event::Click(row, col) => self.click(row, col)?,
                Event::Wheel(up) => {
                    let rows = self.list_rect(0).rows.saturating_sub(1);
                    self.place.wheel(up, self.rows.len(), rows);
                    self.moved();
                }
                Event::Redraw => (),
            }
            self.draw()?;
        }
    }
}

/// An SGR report of the mouse: a button, a column, and a row, both from 1.
fn mouse(bytes: &[u8]) -> Option<Event> {
    let text = std::str::from_utf8(bytes.strip_prefix(b"\x1b[<")?).ok()?;
    let released = text.ends_with('m');
    let mut numbers = text
        .trim_end_matches(['m', 'M'])
        .split(';')
        .map(str::parse::<usize>);
    let mut next = || numbers.next()?.ok();
    let (button, col, row) = (next()?, next()?.checked_sub(1)?, next()?.checked_sub(1)?);
    match button {
        0 if released => Some(Event::Click(row, col)),
        64 => Some(Event::Wheel(true)),
        65 => Some(Event::Wheel(false)),
        _ => None,
    }
}
