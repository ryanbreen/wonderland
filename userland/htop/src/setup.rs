//! The setup screen: how the processes and the meters are shown. What a user changes counts
//! at once, and is written when the program ends.
use crate::{
    app::{App, End, Event},
    cells::Line,
    fields,
    keys::pressed,
    meters,
    panel::{Panel, Place, Rect},
    settings::{Meter, Opt, Screen, LAYOUTS},
    theme::{El, SCHEMES},
};
use bu_screen::Key;

const CATEGORIES: [&str; 5] = [
    "Display options",
    "Header layout",
    "Meters",
    "Screens",
    "Colors",
];
/// What the header layouts are called, in the order of `LAYOUTS`.
const SHARES: [&str; 13] = [
    "1 column  - full width",
    "2 columns - 50/50 (default)",
    "2 columns - 33/67",
    "2 columns - 67/33",
    "3 columns - 33/34/33",
    "3 columns - 25/25/50",
    "3 columns - 25/50/25",
    "3 columns - 50/25/25",
    "3 columns - 40/30/30",
    "3 columns - 30/40/30",
    "3 columns - 30/30/40",
    "3 columns - 40/20/40",
    "4 columns - 25/25/25/25",
];

/// A line of the display options.
#[derive(Clone, Copy)]
enum Item {
    Heading,
    Tree,
    TreeByPid,
    Collapsed,
    Flag(Opt),
    /// A number from the first to the last one.
    Number(Opt, i32, i32),
}
use Item::*;
#[rustfmt::skip]
const OPTIONS: [(Item, &str); 35] = [
    (Heading, "For current screen tab: "),
    (Tree, "Tree view"),
    (TreeByPid, "- Tree view is always sorted by PID (htop 2 behavior)"),
    (Collapsed, "- Tree view is collapsed by default"),
    (Heading, "Global options:"),
    (Flag(Opt::ScreenTabs), "Show tabs for screens"),
    (Flag(Opt::ShadowOtherUsers), "Shadow other users' processes"),
    (Flag(Opt::HideKernelThreads), "Hide kernel threads"),
    (Flag(Opt::HideUserThreads), "Hide userland process threads"),
    (Flag(Opt::HideInContainer), "Hide processes running in containers"),
    (Flag(Opt::HighlightThreads), "Display threads in a different color"),
    (Flag(Opt::ShowThreadNames), "Show custom thread names"),
    (Flag(Opt::ShowProgramPath), "Show program path"),
    (Flag(Opt::HighlightBaseName), "Highlight program \"basename\""),
    (Flag(Opt::HighlightDeletedExe), "Highlight out-dated/removed programs (red) / libraries (yellow)"),
    (Flag(Opt::ShadowDistributionPath), "Shadow distribution path prefixes"),
    (Flag(Opt::ShowMergedCommand), "Merge exe, comm and cmdline in Command"),
    (Flag(Opt::FindCommInCmdline), "- Try to find comm in cmdline (when Command is merged)"),
    (Flag(Opt::StripExeFromCmdline), "- Try to strip exe from cmdline (when Command is merged)"),
    (Flag(Opt::HighlightMegabytes), "Highlight large numbers in memory counters"),
    (Flag(Opt::HeaderMargin), "Leave a margin around header"),
    (Flag(Opt::DetailedCpuTime), "Detailed CPU time (System/IO-Wait/Hard-IRQ/Soft-IRQ/Steal/Guest)"),
    (Flag(Opt::CpuCountFromOne), "Count CPUs from 1 instead of 0"),
    (Flag(Opt::UpdateProcessNames), "Update process names on every refresh"),
    (Flag(Opt::AccountGuest), "Add guest time in CPU meter percentage"),
    (Flag(Opt::ShowCpuUsage), "Also show CPU percentage numerically"),
    (Flag(Opt::ShowCpuFrequency), "Also show CPU frequency"),
    (Flag(Opt::ShowCpuTemperature), "Also show CPU temperature (requires libsensors)"),
    (Flag(Opt::DegreeFahrenheit), "- Show temperature in degree Fahrenheit instead of Celsius"),
    (Flag(Opt::ShowCachedMemory), "Show cached memory in graph and bar modes"),
    (Flag(Opt::EnableMouse), "Enable the mouse"),
    (Number(Opt::Delay, 1, 255), "Update interval (in seconds)"),
    (Flag(Opt::HighlightChanges), "Highlight new and old processes"),
    (Number(Opt::HighlightDelay, 1, 86400), "- Highlight time (in seconds)"),
    (Number(Opt::HideFunctionBar, 0, 2),
        "Hide main function bar (0 - off, 1 - on ESC until next input, 2 - permanently)"),
];

const NONE: &str = "      ";
#[rustfmt::skip]
const PLAIN_BAR: [(&str, &str); 10] = [
    ("F1", NONE), ("F2", NONE), ("F3", NONE), ("F4", NONE), ("F5", NONE),
    ("F6", NONE), ("F7", NONE), ("F8", NONE), ("F9", NONE), ("F10", "Done  "),
];
#[rustfmt::skip]
const NUMBER_BAR: [(&str, &str); 10] = [
    ("  ", NONE), ("  ", NONE), ("  ", NONE), ("  ", NONE), ("  ", NONE),
    ("  ", NONE), ("F7", "Dec   "), ("F8", "Inc   "), ("  ", NONE), ("F10", "Done  "),
];
#[rustfmt::skip]
const METER_BAR: [(&str, &str); 5] = [
    ("Space", "Style "), ("Enter", "Move  "), ("  ", "                                       "),
    ("Del", "Delete"), ("F10", "Done  "),
];
#[rustfmt::skip]
const MOVED_BAR: [(&str, &str); 9] = [
    ("Space", "Style "), ("Enter", "Lock  "), ("Up", "Up    "), ("Dn", "Down  "), ("<-", "Left  "),
    ("->", "Right "), ("  ", "       "), ("Del", "Delete"), ("F10", "Done  "),
];
const ADD_BAR: [(&str, &str); 2] = [("Enter", "Add   "), ("Esc", "Done   ")];

/// The longest name of a screen.
const NAME_LENGTH: usize = 19;
const CATEGORY_WIDTH: usize = 16;
const COLUMN_WIDTH: usize = 20;

/// Where the user is.
#[derive(Default)]
struct Setup {
    /// The panel that takes the keys. The first one has the categories.
    focus: usize,
    /// The category whose panels these are, and the bar of each.
    shown: usize,
    places: Vec<Place>,
    /// Whether what is under the bar moves along with it.
    moving: bool,
    /// The start of an item, as far as it is typed.
    typed: String,
    /// The name of a screen while it is typed.
    name: Option<String>,
    /// The first bytes of a character of it.
    part: Vec<u8>,
}
impl Setup {
    fn category(&self) -> usize {
        self.places[0].selected
    }
    fn at(&self, panel: usize) -> usize {
        self.places[panel].selected
    }
}

fn labels(changes: &[(usize, &'static str)]) -> Vec<(&'static str, &'static str)> {
    let mut bar = PLAIN_BAR.to_vec();
    changes
        .iter()
        .for_each(|(key, label)| bar[key - 1].1 = label);
    bar
}

impl App {
    pub fn setup(&mut self) -> Result<(), End> {
        let mut at = Setup {
            places: vec![Place::default(); 2],
            ..Setup::default()
        };
        loop {
            let places = self.draw_setup(&mut at)?;
            let panel = |row, col| {
                places
                    .iter()
                    .rposition(|r| r.holds(row, r.col) && r.col <= col)
            };
            let bar_shown = self.setup_bar();
            match self.event()? {
                Event::Redraw => (),
                Event::Wheel(up) => {
                    let (count, rows) = (self.count(&at, at.focus), places[at.focus].rows);
                    at.places[at.focus].wheel(up, count, rows.saturating_sub(1));
                    self.settle(&mut at);
                }
                Event::Click(row, col) if row + 1 == self.grid.rows && bar_shown => {
                    if let Some(key) = pressed(&self.labels(&at), col) {
                        let rect = places[at.focus];
                        if self.setup_key(&mut at, &key, rect) {
                            return Ok(());
                        }
                    }
                }
                Event::Click(row, col) => {
                    let Some(n) = panel(row, col).filter(|_| at.name.is_none()) else {
                        continue;
                    };
                    let line = row.checked_sub(places[n].row + 1);
                    let line = line.map(|line| line + at.places[n].top);
                    let last = self.count(&at, n).checked_sub(1);
                    let Some((line, last)) = line.zip(last) else {
                        continue;
                    };
                    if at.focus != n {
                        (at.focus, at.moving) = (n, false);
                    }
                    at.places[n].selected = line.min(last);
                    let acts = match at.category() {
                        2 => false,
                        3 => n == 1 || n == 2,
                        _ => n > 0,
                    };
                    if acts {
                        self.setup_key(&mut at, &Key::Enter, places[n]);
                    }
                    self.settle(&mut at);
                }
                Event::Key(key) => {
                    let rect = places[at.focus];
                    if self.setup_key(&mut at, &key, rect) {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// After the bar has moved: another category has other panels.
    fn settle(&mut self, at: &mut Setup) {
        let panels = 1 + match at.category() {
            2 => self.settings.header.len() + 1,
            3 => 3,
            _ => 1,
        };
        if at.shown != at.category() {
            at.shown = at.category();
            at.places.truncate(1);
        }
        at.places.resize(panels, Place::default());
        for n in 0..panels {
            let last = self.count(at, n).saturating_sub(1);
            at.places[n].selected = at.places[n].selected.min(last);
        }
    }

    /// The lines of a panel.
    fn count(&self, at: &Setup, panel: usize) -> usize {
        match (at.category(), panel) {
            (_, 0) => CATEGORIES.len(),
            (0, _) => OPTIONS.len(),
            (1, _) => LAYOUTS.len(),
            (2, n) => match self.settings.header.get(n - 1) {
                Some(column) => column.len(),
                None => self.available_meters().len(),
            },
            (3, 1) => self.settings.screens.len(),
            (3, 2) => self.settings.screens[at.at(1)].columns.len(),
            (3, _) => fields::offered(self.settings.native).count(),
            _ => SCHEMES.len(),
        }
    }
    fn available_meters(&self) -> Vec<String> {
        let one = (1..=self.system.processors()).map(|n| format!("CPU({n})"));
        meters::offered(self.settings.native)
            .map(String::from)
            .chain(one)
            .collect()
    }

    fn setup_panel(&self, at: &Setup, panel: usize) -> Panel {
        let text = self.theme.get(El::Text);
        let plain = |t: &str| Line::new(t, text);
        let moved = |n: usize| panel == at.focus && at.moving && n == at.at(panel);
        let taken = |n: usize, t: &str| match moved(n) {
            true => plain(&format!(
                "{} {t}",
                if self.ascii { "+" } else { "\u{2195}" }
            )),
            false => plain(t),
        };
        let choice = |on: bool, name: &str| self.option(if on { "x" } else { " " }, name);
        let settings = &self.settings;
        let from_one = settings.on(Opt::CpuCountFromOne);
        let (title, items): (String, Vec<Line>) = match (at.category(), panel) {
            (_, 0) => ("Categories".into(), CATEGORIES.map(plain).to_vec()),
            (0, _) => {
                let items = OPTIONS.iter().map(|(item, name)| {
                    let screen = settings.screen();
                    match *item {
                        Heading if name.ends_with(' ') => Line::new(
                            &format!("{name}{}", screen.name),
                            self.theme.get(El::HelpKey),
                        ),
                        Heading => Line::new(name, self.theme.get(El::HelpKey)),
                        Tree => choice(screen.tree, name),
                        TreeByPid => choice(screen.tree_by_pid, name),
                        Collapsed => choice(screen.collapsed, name),
                        Flag(option) => choice(settings.on(option), name),
                        Number(option, ..) => {
                            let value = settings.get(option);
                            let value = match option {
                                Opt::Delay => format!("{}.{}", value / 10, value % 10),
                                _ => value.to_string(),
                            };
                            self.option(&value, name)
                        }
                    }
                });
                ("Display options".into(), items.collect())
            }
            (1, _) => {
                let items = SHARES.iter().enumerate();
                let items = items.map(|(n, name)| choice(n == settings.layout, name));
                ("Header Layout".into(), items.collect())
            }
            (2, n) => match settings.header.get(n - 1) {
                Some(column) => {
                    let items = column.iter().enumerate().map(|(n, meter)| {
                        let title = meters::title(&meter.name, from_one);
                        taken(n, &format!("{title} [{}]", meters::mode_name(meter.mode)))
                    });
                    (format!("Column {n}"), items.collect())
                }
                None => {
                    let items = self.available_meters();
                    let items = items
                        .iter()
                        .map(|name| plain(&meters::about(name, from_one)));
                    ("Available meters".into(), items.collect())
                }
            },
            (3, 1) => {
                let items = settings.screens.iter().enumerate();
                let items = items.map(|(n, screen)| match &at.name {
                    Some(name) if n == at.at(1) => plain(name),
                    _ => taken(n, &screen.name),
                });
                ("Screens".into(), items.collect())
            }
            (3, 2) => {
                let columns = settings.screens[at.at(1)].columns.iter().enumerate();
                let items = columns.map(|(n, &c)| taken(n, fields::get(c).name));
                ("Active Columns".into(), items.collect())
            }
            (3, _) => {
                let items = fields::offered(settings.native);
                let items = items.map(|f| plain(&format!("{} - {}", f.name, f.about)));
                ("Available Columns".into(), items.collect())
            }
            _ => {
                let scheme = settings.get(Opt::ColorScheme) as usize;
                let items = SCHEMES.iter().enumerate();
                let items = items.map(|(n, name)| choice(n == scheme, name));
                ("Colors".into(), items.collect())
            }
        };
        Panel {
            title,
            items,
            place: at.places[panel],
        }
    }
    fn option(&self, value: &str, name: &str) -> Line {
        let [box_, mark, text] =
            [El::CheckBox, El::CheckMark, El::Text].map(|part| self.theme.get(part));
        let mut line = Line::new("[", box_);
        line.push(value, mark);
        line.push("]", box_);
        line.push(&" ".repeat(5usize.saturating_sub(value.len())), box_);
        line.push(name, text);
        line
    }

    /// Whether the last row has labels.
    fn setup_bar(&self) -> bool {
        self.settings.get(Opt::HideFunctionBar) < 2
    }
    fn labels(&self, at: &Setup) -> Vec<(&'static str, &'static str)> {
        const MOVE: [(usize, &str); 3] = [(7, "MoveUp"), (8, "MoveDn"), (9, "Remove")];
        match (at.category(), at.focus) {
            (0, 1) if matches!(OPTIONS[at.at(1)].0, Number(..)) => NUMBER_BAR.to_vec(),
            (2, n) if n > self.settings.header.len() => ADD_BAR.to_vec(),
            (2, 1..) if at.moving => MOVED_BAR.to_vec(),
            (2, 1..) => METER_BAR.to_vec(),
            (3, 1) => labels(&[&[(2, "Rename"), (5, "New   ")], &MOVE[..]].concat()),
            (3, 2) => labels(&MOVE),
            (3, 3) => labels(&[(5, "Add   ")]),
            _ => PLAIN_BAR.to_vec(),
        }
    }

    fn draw_setup(&mut self, at: &mut Setup) -> Result<Vec<Rect>, End> {
        self.settle(at);
        let row = self.draw_header();
        let tabs = usize::from(self.tabs_shown());
        if tabs > 0 {
            self.draw_tabs(row, &["Setup".into()], 0);
        }
        let row = row + tabs;
        let bar_shown = self.setup_bar();
        let rows = self.grid.rows.saturating_sub(row + usize::from(bar_shown));
        let count = at.places.len();
        let width = |n: usize| match n {
            0 => CATEGORY_WIDTH,
            n if n + 1 == count => usize::MAX / 2,
            _ => COLUMN_WIDTH,
        };
        // Panels before the one in use make room for it when all do not fit.
        let needed = |first: usize| {
            let widths = (first..=at.focus).map(|n| 1 + width(n).min(COLUMN_WIDTH));
            CATEGORY_WIDTH + widths.sum::<usize>()
        };
        let mut first = 1;
        while first < at.focus && needed(first) > self.grid.cols {
            first += 1;
        }
        let mut places = Vec::new();
        let mut col = 0;
        for n in 0..count {
            let end = self.grid.cols;
            let hidden = n > 0 && n < first || col >= end;
            let rect = Rect {
                row,
                col,
                rows: if hidden { 0 } else { rows },
                cols: width(n).min(end.saturating_sub(col)),
            };
            places.push(rect);
            if hidden {
                continue;
            }
            let mut panel = self.setup_panel(at, n);
            let bar = self.theme.get(match n == at.focus {
                true if at.moving => El::Followed,
                true if at.name.is_some() => El::Typed,
                true => El::Selected,
                _ => El::Unfocused,
            });
            panel.draw(&mut self.grid, rect, self.theme.get(El::Header), bar);
            at.places[n] = panel.place;
            col += rect.cols + 1;
        }
        if bar_shown {
            let bar = self.labels(at);
            let end = self.draw_bar(&bar);
            self.end_bar(end);
        }
        let cursor = at.name.as_ref().map(|name| {
            let (rect, place) = (places[1], at.places[1]);
            let col = rect.col + name.chars().count();
            (
                rect.row + 1 + place.selected - place.top,
                col.min(self.grid.cols - 1),
            )
        });
        self.paint(cursor)?;
        Ok(places)
    }

    /// What a key does. True when it leaves the setup.
    fn setup_key(&mut self, at: &mut Setup, key: &Key, rect: Rect) -> bool {
        if at.name.is_some() {
            self.name_key(at, key);
            return false;
        }
        let (focus, line) = (at.focus, at.at(at.focus));
        let columns = self.settings.header.len();
        let in_column = at.category() == 2 && (1..=columns).contains(&focus);
        match key {
            Key::Escape | Key::Byte(b'q') | Key::Function(10) => return true,
            Key::Left | Key::Right if in_column && at.moving => {
                self.move_meter(at, *key == Key::Right);
                return false;
            }
            Key::Left | Key::Right => {
                // Empty columns have nothing to go to.
                let next = match key {
                    Key::Left => (0..focus).rev().find(|&n| self.count(at, n) > 0),
                    _ => (focus + 1..at.places.len()).find(|&n| self.count(at, n) > 0),
                };
                if let Some(next) = next {
                    (at.focus, at.moving) = (next, false);
                }
                return false;
            }
            _ => (),
        }
        let done = match (at.category(), focus) {
            (0, 1) => self.option_key(key, line),
            (1, 1) if chosen(key) => {
                self.settings.set_layout(line);
                true
            }
            (2, _) if in_column => self.meter_key(at, key),
            (2, 1..) => self.add_meter(at, key),
            (3, 1) => self.screen_key(at, key),
            (3, 2) => self.column_key(at, key),
            (3, 3) if matches!(key, Key::Enter | Key::Function(5)) => {
                let (screen, before) = (at.at(1), at.at(2));
                let Some(field) = fields::offered(self.settings.native).nth(line) else {
                    return true;
                };
                let screen = &mut self.settings.screens[screen];
                screen.columns.insert(before, field.id);
                at.places[2].selected += 1;
                self.settings.changed = true;
                self.complete();
                true
            }
            (4, 1) if chosen(key) => {
                self.settings.set(Opt::ColorScheme, line as i32);
                self.restyle();
                true
            }
            _ => false,
        };
        if !done {
            let count = self.count(at, focus);
            at.places[focus].key(key, count, rect.rows.saturating_sub(1));
            // The start of a name can be typed where letters have no other use.
            let mut panel = self.setup_panel(at, focus);
            match focus == 0 || (at.category(), focus) == (3, 3) {
                true if panel.type_name(&mut at.typed, key) => at.places[focus] = panel.place,
                _ => at.typed.clear(),
            }
            at.places[focus].left = 0;
        }
        false
    }

    fn option_key(&mut self, key: &Key, line: usize) -> bool {
        let step = match key {
            Key::Byte(b'-') | Key::Function(7) => -1,
            Key::Byte(b'+') | Key::Function(8) => 1,
            _ if chosen(key) => 0,
            _ => return false,
        };
        match OPTIONS[line].0 {
            Number(option, least, most) => {
                let value = self.settings.get(option) + step + i32::from(step == 0);
                let value = match value > most && step == 0 {
                    true => least,
                    false => value.clamp(least, most),
                };
                self.settings.set(option, value);
            }
            _ if step != 0 => return false,
            Heading => (),
            Tree => self.settings.screen_mut().tree ^= true,
            TreeByPid => self.settings.screen_mut().tree_by_pid ^= true,
            Collapsed => {
                self.settings.screen_mut().collapsed ^= true;
                self.selection.turned.clear();
            }
            Flag(option) => {
                self.settings.toggle(option);
                if option == Opt::EnableMouse {
                    self.set_mouse(self.settings.on(option));
                }
            }
        }
        self.complete();
        true
    }

    /// Change the meters in one column of the header.
    fn meter_key(&mut self, at: &mut Setup, key: &Key) -> bool {
        let (column, line) = (at.focus - 1, at.at(at.focus));
        let meters = &mut self.settings.header[column];
        match key {
            // The last one of the column has been taken out.
            _ if meters.is_empty() => return true,
            Key::Byte(b' ' | b't') => {
                let meter = &mut meters[line];
                meter.mode = meters::next_mode(&meter.name, meter.mode);
            }
            Key::Enter => {
                at.moving ^= true;
                return true;
            }
            Key::Delete | Key::Function(9) => {
                meters.remove(line);
                at.moving = false;
            }
            _ => match step(key, at.moving) {
                Some(down) => at.places[at.focus].selected = shift(meters, line, down),
                None => return false,
            },
        }
        self.settings.changed = true;
        true
    }
    /// Take the meter under the bar to the column beside its own.
    fn move_meter(&mut self, at: &mut Setup, right: bool) {
        let (from, line) = (at.focus, at.at(at.focus));
        let to = if right { from + 1 } else { from - 1 };
        if !(1..=self.settings.header.len()).contains(&to) {
            return;
        }
        let meter = self.settings.header[from - 1].remove(line);
        let column = &mut self.settings.header[to - 1];
        let line = line.min(column.len());
        column.insert(line, meter);
        at.places[to].selected = line;
        at.focus = to;
        self.settings.changed = true;
    }
    fn add_meter(&mut self, at: &mut Setup, key: &Key) -> bool {
        let columns = self.settings.header.len();
        let column = match key {
            Key::Enter | Key::Function(6) | Key::Byte(b'r') => columns,
            Key::Function(5) | Key::Byte(b'l') => 1,
            _ => return false,
        };
        let name = self.available_meters().swap_remove(at.at(at.focus));
        let mode = meters::default_mode(&name);
        let meters = &mut self.settings.header[column - 1];
        meters.push(Meter { name, mode });
        at.places[column].selected = meters.len() - 1;
        if column == columns {
            (at.focus, at.moving) = (column, true);
        }
        self.settings.changed = true;
        true
    }

    fn screen_key(&mut self, at: &mut Setup, key: &Key) -> bool {
        let line = at.at(1);
        let settings = &mut self.settings;
        match key {
            Key::Enter => {
                at.moving ^= true;
                return true;
            }
            Key::Function(2) => {
                at.name = Some(settings.screens[line].name.clone());
                at.moving = false;
                return true;
            }
            Key::Function(5) | Key::Byte(0x0e) => {
                let screen = Screen::new("New", &[fields::PID, fields::COMMAND], fields::PID);
                settings.screens.insert(line + 1, screen);
                settings.active += usize::from(settings.active > line);
                at.places[1].selected = line + 1;
                at.name = Some("New".into());
                at.moving = false;
            }
            Key::Delete | Key::Function(9) => {
                if settings.screens.len() > 1 {
                    settings.screens.remove(line);
                    let before = settings.active > line;
                    settings.active -= usize::from(before);
                    settings.active = settings.active.min(settings.screens.len() - 1);
                }
                at.moving = false;
            }
            _ => match step(key, at.moving) {
                Some(down) => {
                    let to = shift(&mut settings.screens, line, down);
                    at.places[1].selected = to;
                    // The tab in use stays in use.
                    settings.active = match settings.active {
                        n if n == line => to,
                        n if n == to => line,
                        n => n,
                    };
                }
                None => return false,
            },
        }
        self.settings.changed = true;
        self.complete();
        true
    }
    fn name_key(&mut self, at: &mut Setup, key: &Key) {
        let Some(name) = &mut at.name else { return };
        match key {
            Key::Enter => {
                let screen = &mut self.settings.screens[at.places[1].selected];
                self.settings.changed |= screen.name != *name;
                screen.name = std::mem::take(name);
                at.name = None;
            }
            Key::Escape => at.name = None,
            Key::Backspace | Key::Byte(0x08) => drop(name.pop()),
            // The file has a name before an equals sign.
            Key::Byte(b'=') => (),
            Key::Byte(b @ (b' '..=b'~' | 0x80..)) => {
                at.part.push(*b);
                match std::str::from_utf8(&at.part) {
                    Ok(whole) => {
                        if name.chars().count() < NAME_LENGTH {
                            name.push_str(whole);
                        }
                        at.part.clear();
                    }
                    Err(e) if e.error_len().is_some() => at.part.clear(),
                    Err(_) => (),
                }
            }
            _ => (),
        }
    }

    fn column_key(&mut self, at: &mut Setup, key: &Key) -> bool {
        let line = at.at(2);
        let columns = &mut self.settings.screens[at.at(1)].columns;
        match key {
            Key::Enter => {
                at.moving ^= true;
                return true;
            }
            Key::Delete | Key::Function(9) => {
                if columns.len() > 1 {
                    columns.remove(line);
                }
                at.moving = false;
            }
            _ => match step(key, at.moving) {
                Some(down) => at.places[2].selected = shift(columns, line, down),
                None => return false,
            },
        }
        self.settings.changed = true;
        self.complete();
        true
    }
}

fn chosen(key: &Key) -> bool {
    matches!(key, Key::Enter | Key::Byte(b' '))
}
/// Whether a key moves an item down, or up.
fn step(key: &Key, moving: bool) -> Option<bool> {
    match key {
        Key::Up if moving => Some(false),
        Key::Down if moving => Some(true),
        Key::Function(7) | Key::Byte(b'[' | b'-') => Some(false),
        Key::Function(8) | Key::Byte(b']' | b'+') => Some(true),
        _ => None,
    }
}
/// Move an item one place, and give its new one.
fn shift<T>(items: &mut [T], line: usize, down: bool) -> usize {
    let to = match down {
        true => (line + 1).min(items.len().saturating_sub(1)),
        false => line.saturating_sub(1),
    };
    items.swap(line, to);
    to
}
