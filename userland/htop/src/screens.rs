//! What takes the place of the list for a while: menus beside it, pages about one process,
//! and the help.
use crate::{
    app::{App, Bar, End, Event, SAVED},
    cells::Line,
    fields,
    keys::{pressed, Change, Finder, Target, Typing},
    list,
    panel::{self, Panel, Place, Rect},
    settings::Opt,
    system::{output, program},
    theme::El,
};
use bu_proc::Proc;
use bu_screen::Key;
use bu_sys::{
    klog::{
        ioprio, sched_getaffinity, sched_getscheduler, sched_priority_range, sched_setaffinity,
        sched_setscheduler,
    },
    signal::{signame, LAST_NAMED, SIGIO, SIGKILL, SIGTERM},
};
use std::{
    fmt::Write,
    io::{self, BufRead, BufReader, Read},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, TrySendError},
    time::Duration,
};

/// What a user does in a menu.
enum Answer {
    Chosen(usize),
    Space(usize),
    Left,
}
const LEAVE: (&str, &str) = ("Esc", "Cancel ");

/// Whether a key leaves a menu or a page.
fn leaves(key: &Key) -> bool {
    matches!(key, Key::Escape | Key::Byte(b'q') | Key::Function(10))
}

impl App {
    /// Let the user choose from a menu beside the list, which goes on behind it. Text typed
    /// goes to an item, but where `marks` is set a space is an answer.
    fn ask(
        &mut self,
        menu: &mut Panel,
        width: usize,
        label: &str,
        marks: bool,
    ) -> Result<Answer, End> {
        let bar = [("Enter", label), LEAVE];
        let mut typed = String::new();
        self.with_bar = true;
        // The bar stays on the process that the menu was opened for.
        let followed = self.following;
        self.following = self.selected().map(|t| t.pid);
        let answer = loop {
            self.draw_list(width + 1);
            let rect = Rect {
                cols: width,
                ..self.list_rect(0)
            };

            let (title, look) = (self.theme.get(El::Header), self.theme.get(El::Selected));
            menu.draw(&mut self.grid, rect, title, look);
            let col = self.draw_bar(&bar);
            self.end_bar(col);
            self.paint(None)?;
            let key = match self.event()? {
                Event::Redraw => continue,
                Event::Wheel(up) => {
                    menu.wheel(up, rect);
                    continue;
                }
                Event::Click(row, col) if row + 1 == self.grid.rows => match pressed(&bar, col) {
                    Some(key) => key,
                    None => continue,
                },
                Event::Click(row, col) => {
                    if let Some(item) = menu.at(row, rect).filter(|_| rect.holds(row, col)) {
                        menu.place.selected = item;
                    }
                    continue;
                }
                Event::Key(key) => key,
            };
            if leaves(&key) {
                break Answer::Left;
            }
            match key {
                Key::Enter => break Answer::Chosen(menu.place.selected),
                Key::Byte(b' ') if marks => break Answer::Space(menu.place.selected),
                _ if menu.key(&key, rect) => {
                    menu.place.left = 0;
                    typed.clear();
                }
                _ => drop(menu.type_name(&mut typed, &key)),
            }
        };
        self.with_bar = false;
        self.following = followed;
        Ok(answer)
    }
    /// Let the user choose one of some names, from that in force. The answer is its number.
    fn choose(
        &mut self,
        title: &str,
        width: usize,
        label: &str,
        names: impl IntoIterator<Item = String>,
        at: usize,
    ) -> Result<Option<usize>, End> {
        let text = self.theme.get(El::Text);
        let items = names.into_iter().map(|name| Line::new(&name, text));
        let mut menu = Panel {
            title: title.into(),
            items: items.collect(),
            place: Place {
                selected: at,
                ..Place::default()
            },
        };
        Ok(match self.ask(&mut menu, width, label, false)? {
            Answer::Chosen(n) => Some(n),
            _ => None,
        })
    }

    pub fn sort_menu(&mut self) -> Result<(), End> {
        let screen = self.settings.screen();
        let columns = screen.columns.clone();
        let sorted = screen.order().0;
        let at = columns.iter().position(|&c| c == sorted).unwrap_or(0);
        let names = columns.iter().map(|&c| fields::get(c).name.to_string());
        let chosen = self.choose("Sort by", 14, "Sort   ", names, at)?;
        // The columns of a newer htop are not known, so there can be none.
        if let Some(&column) = chosen.and_then(|n| columns.get(n)) {
            self.sort_by(column);
        }
        Ok(())
    }

    pub fn user_menu(&mut self) -> Result<(), End> {
        let mut users: Vec<u32> = self.table.tasks.values().map(|t| t.uid).collect();
        users.sort_unstable();
        users.dedup();
        // Users without a name are last, with their numbers.
        let user = |uid: u32| match self.names.get(uid) {
            Some(name) => (false, String::from_utf8_lossy(&name).into_owned(), uid),
            None => (true, uid.to_string(), uid),
        };
        let mut users: Vec<_> = users.into_iter().map(user).collect();
        users.sort_unstable();
        let at = users
            .iter()
            .position(|u| Some(u.2) == self.selection.user)
            .map_or(0, |n| n + 1);
        let names = users.iter().map(|u| u.1.clone());
        let all = std::iter::once("All users".to_string());
        let names = all.chain(names);
        if let Some(n) = self.choose("Show processes of:", 19, "Show   ", names, at)? {
            self.selection.user = n.checked_sub(1).map(|n| users[n].2);
            self.arrange();
        }
        Ok(())
    }

    pub fn signal_menu(&mut self) -> Result<(), End> {
        let targets = self.targets();
        if targets.is_empty() {
            return Ok(());
        }
        let signals = signals();
        let at = signals.iter().position(|s| s.0 == self.signal).unwrap_or(0);
        let names = signals.iter().map(|(n, name)| format!("{n:2} {name}"));
        let chosen = self.choose("Send signal:", 14, "Send   ", names, at)?;
        if let Some(signal) = chosen.map(|n| signals[n].0).filter(|&n| n != 0) {
            self.signal = signal;
            self.each(&targets, |_, pid| bu_sys::signal::kill(pid as i32, signal));
        }
        Ok(())
    }

    pub fn disk_menu(&mut self) -> Result<(), End> {
        /// ioprio_set(2): one process, and the classes in the upper bits.
        const PROCESS: u32 = 1;
        let class = |class: u32, level: u32| class << 13 | level;
        let mut values = vec![(0, "None (based on nice)".to_string())];
        for (n, name) in [(1, "Realtime"), (2, "Best-effort")] {
            for level in 0..8 {
                let note = ["(High)", "(Low)"][usize::from(level > 0)];
                let note = if level % 7 == 0 { note } else { "" };
                let text = format!("{name} {level} {note}");
                values.push((class(n, level), text.trim_end().into()));
            }
        }
        values.push((class(3, 7), "Idle".into()));
        let targets = self.targets();
        let Some(now) = self.first(&targets, |pid| ioprio(PROCESS, pid, None)) else {
            return Ok(());
        };
        let at = match now >> 13 {
            0 => 0,
            3 => values.len() - 1,
            _ => values.iter().position(|v| v.0 == now).unwrap_or(0),
        };
        let names = values.iter().map(|v| v.1.clone());
        if let Some(n) = self.choose("IO Priority:", 20, "Set    ", names, at)? {
            self.each(&targets, |_, pid| ioprio(PROCESS, pid, Some(values[n].0)));
        }
        Ok(())
    }

    pub fn policy_menu(&mut self) -> Result<(), End> {
        const RESET_ON_FORK: u32 = 0x4000_0000;
        const POLICIES: [(u32, &str); 5] = [
            (0, "Other"),
            (1, "FiFo"),
            (2, "RoundRobin"),
            (3, "Batch"),
            (5, "Idle"),
        ];
        let targets = self.targets();
        let Some(now) = self.first(&targets, sched_getscheduler) else {
            return Ok(());
        };
        let mut reset = now & RESET_ON_FORK != 0;
        let now = now & !RESET_ON_FORK;
        // The menu opens one line above the policy in force, as Debian's does.
        let mut at = POLICIES.iter().position(|p| p.0 == now).unwrap_or(0);
        let policy = loop {
            let reset_line = format!("Reset on fork: {}", if reset { "on" } else { "off" });
            let names = POLICIES.iter().map(|p| p.1.to_string());
            let names = std::iter::once(reset_line).chain(names);
            match self.choose("New policy:", 18, "Select ", names, at)? {
                None => return Ok(()),
                Some(0) => (reset, at) = (!reset, 0),
                Some(n) => break POLICIES[n - 1].0,
            }
        };
        // Only a policy of real time has priorities.
        let (low, high) = sched_priority_range(policy).unwrap_or_default();
        let mut priority = low;
        if high > low {
            let middle = usize::try_from((high - low) / 2).unwrap_or(0);
            let names = (low..=high).map(|n| n.to_string());
            match self.choose("Priority:", 14, "Select ", names, middle)? {
                None => return Ok(()),
                Some(n) => priority += n as i32,
            }
        }
        let policy = policy | if reset { RESET_ON_FORK } else { 0 };
        self.each(&targets, |_, pid| sched_setscheduler(pid, policy, priority));
        Ok(())
    }

    pub fn processor_menu(&mut self) -> Result<(), End> {
        let mut mask = [0; 1024];
        let targets = self.targets();
        let Some(length) = self.first(&targets, |pid| sched_getaffinity(pid, &mut mask)) else {
            return Ok(());
        };
        let online = self.system.cpus.iter().skip(1).enumerate();
        let online: Vec<usize> = online.filter(|(_, c)| c.online).map(|(n, _)| n).collect();
        let one = usize::from(self.settings.on(Opt::CpuCountFromOne));
        let mut place = Place::default();
        loop {
            let (box_, mark, text) = (El::CheckBox, El::CheckMark, El::Text);
            let [box_, mark, text] = [box_, mark, text].map(|part| self.theme.get(part));
            let item = |&n: &usize| {
                let on = mask[n / 8] & 1 << (n % 8) != 0;
                let mut line = Line::new("[", box_);
                line.push(if on { "x" } else { " " }, mark);
                line.push("]", box_);
                line.push(&format!(" CPU {}", n + one), text);
                line
            };
            let mut menu = Panel {
                title: "Use CPUs:".into(),
                items: online.iter().map(item).collect(),
                place,
            };
            match self.ask(&mut menu, 14, "Set    ", true)? {
                Answer::Left => return Ok(()),
                Answer::Space(n) => {
                    if let Some(n) = online.get(n) {
                        mask[n / 8] ^= 1 << (n % 8);
                    }
                }
                Answer::Chosen(_) => break,
            }
            place = menu.place;
        }
        self.each(&targets, |_, pid| sched_setaffinity(pid, &mask[..length]));
        Ok(())
    }
}

/// The signals that a process can get here, and 0 for none.
fn signals() -> Vec<(i32, String)> {
    let mut list = vec![(0, "Cancel".to_string())];
    let linux = cfg!(any(target_os = "linux", target_os = "breenix"));
    for n in 1..=LAST_NAMED {
        let name = signame(n);
        if name.contains("UNKNOWN") {
            continue;
        }
        list.push((n, name.into()));
        // Two have another name in older programs.
        if n == bu_sys::signal::SIGABRT {
            list.push((n, "SIGIOT".into()));
        } else if n == SIGIO && linux {
            list.push((n, "SIGPOLL".into()));
        }
    }
    let real = bu_sys::real_time::range();
    for n in real.clone() {
        let name = match n - real.start() {
            0 => "SIGRTMIN".to_string(),
            more => format!("SIGRTMIN+{more}"),
        };
        list.push((n, name));
    }
    list
}

/// A page about one process.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Info {
    Environment,
    Command,
    Locks,
    Files,
    Trace,
}
const PAGE_BAR: [(&str, &str); 4] = [
    ("F3", "Search "),
    ("F4", "Filter "),
    ("F5", "Refresh"),
    ("Esc", "Done   "),
];
const TRACE_BAR: [(&str, &str); 5] = [
    ("F3", "Search "),
    ("F4", "Filter "),
    ("F8", "AutoScroll "),
    ("F9", "Stop Tracing   "),
    ("Esc", "Done   "),
];
/// Lines of a trace that are kept, and those that can wait to be shown.
const MOST: usize = 100_000;
const QUEUE: usize = 10_000;
const ENDED: &str = "The process has ended.";

#[derive(Default)]
struct Page {
    title: String,
    columns: String,
    lines: Vec<String>,
    /// The lines that the filter leaves.
    shown: Vec<usize>,
    place: Place,
    finder: Finder,
}
impl Page {
    fn sift(&mut self) {
        let filter = &self.finder.filter;
        self.shown = (0..self.lines.len())
            .filter(|&n| list::matches(&self.lines[n], filter))
            .collect();
    }
    fn add(&mut self, line: String) {
        if self.lines.len() == MOST {
            self.lines.drain(..MOST / 2);
            self.sift();
        }
        if list::matches(&line, &self.finder.filter) {
            self.shown.push(self.lines.len());
        }
        self.lines.push(line);
    }
    /// A key while text is typed into the last row.
    fn type_key(&mut self, key: &Key) {
        match self.finder.key(key) {
            Change::Search(step) => {
                let (shown, lines) = (&self.shown, &self.lines);
                let text = |n: usize| Some(lines[shown[n]].as_str());
                let found = self
                    .finder
                    .find(step, self.place.selected, shown.len(), text);
                self.place.selected = found.unwrap_or(self.place.selected);
            }
            Change::Filter => {
                let kept = self.shown.get(self.place.selected).copied();
                self.sift();
                let row = self.shown.iter().position(|&n| Some(n) == kept);
                self.place.selected = row.unwrap_or(0);
            }
            Change::Done => (),
        }
    }
}

impl App {
    pub fn info(&mut self, kind: Info) -> Result<(), End> {
        let Some(task) = self.selected() else {
            return Ok(());
        };
        let (pid, tgid, command) = (task.pid, task.tgid, task.command.clone());
        let target = Target::new(task, self.proc.native());
        let what = match kind {
            Info::Environment => "Environment",
            Info::Command => "Command",
            Info::Locks => "Snapshot of file locks",
            Info::Files => "Snapshot of files open in",
            Info::Trace => "Trace",
        };
        let of = if kind == Info::Files { "" } else { " of" };
        let mut page = Page {
            title: format!("{what}{of} process {pid} - {}", command.text),
            columns: match kind {
                Info::Files => FILES.into(),
                Info::Locks => LOCKS.into(),
                _ => String::new(),
            },
            ..Page::default()
        };
        if kind == Info::Trace {
            if !target.is_there(&self.proc) {
                page.add(ENDED.into());
            } else {
                match program("strace") {
                    Ok(_) if self.saved => page.add(SAVED.into()),
                    Ok(strace) => match Trace::start(strace, target.pid) {
                        Ok(started) => self.trace = Some(started),
                        Err(e) => page.add(missing("strace", &e)),
                    },
                    Err(e) => page.add(missing("strace", &e)),
                }
            }
        }
        let mut traces = self.trace.is_some();
        let mut bar = TRACE_BAR;
        let bar: &mut [(&str, &str)] = match kind {
            Info::Trace => &mut bar,
            _ => &mut PAGE_BAR.clone(),
        };
        let (mut follows, mut stopped) = (true, false);
        let mut width = 0;
        self.still = Some(Duration::from_millis(if traces { 100 } else { 60_000 }));
        let end = loop {
            if width != self.grid.cols && (width == 0 || kind == Info::Command) {
                let there = kind == Info::Command || target.is_there(&self.proc);
                page.lines = match kind {
                    Info::Trace => std::mem::take(&mut page.lines),
                    _ if !there => vec![ENDED.into()],
                    Info::Environment => environment(&self.proc, tgid),
                    Info::Command => wrap(&command.text, self.grid.cols),
                    Info::Locks => locks(&self.proc, tgid),
                    Info::Files => {
                        let (columns, lines) = files(tgid, self.saved);
                        page.columns = columns;
                        lines
                    }
                };
                page.sift();
                width = self.grid.cols;
            }
            let before = page.lines.len();
            if let Some(trace) = &self.trace {
                for line in trace.lines.try_iter().take(QUEUE) {
                    // While it is stopped, the lines still have to come out of the pipe: strace
                    // would wait for room in it, and the process for strace.
                    if !stopped {
                        page.add(line);
                    }
                }
            } else if traces {
                page.add("The trace ended when htop was suspended.".into());
                traces = false;
            }
            if follows && kind == Info::Trace && page.lines.len() != before {
                page.place.selected = page.shown.len().saturating_sub(1);
            }
            if let Err(end) = self.draw_page(&mut page, bar) {
                break Err(end);
            }
            let rows = self.grid.rows.saturating_sub(3);
            let key = match self.event() {
                Err(end) => break Err(end),
                Ok(Event::Redraw) => continue,
                Ok(Event::Wheel(up)) => {
                    follows = false;
                    page.place.wheel(up, page.shown.len(), rows);
                    continue;
                }
                Ok(Event::Click(row, col)) if row + 1 == self.grid.rows => {
                    let bar = page.finder.bar().map_or(&*bar, |b| b.0);
                    match pressed(bar, col) {
                        Some(key) => key,
                        None => continue,
                    }
                }
                Ok(Event::Click(row, _)) => {
                    let row = page.place.top + row.saturating_sub(2);
                    if row < page.shown.len() {
                        (page.place.selected, follows) = (row, false);
                    }
                    continue;
                }
                Ok(Event::Key(key)) => key,
            };
            if page.finder.typing.is_some() {
                follows = false;
                page.type_key(&key);
                continue;
            }
            if leaves(&key) {
                break Ok(());
            }
            if page.place.key(&key, page.shown.len(), rows) {
                follows = false;
                continue;
            }
            match key {
                Key::Function(3) | Key::Byte(b'/') => page.finder.start(Typing::Search),
                Key::Function(4) | Key::Byte(b'\\') => page.finder.start(Typing::Filter),
                Key::Function(5) | Key::Byte(0x0c) => {
                    self.redraw();
                    if kind != Info::Trace {
                        width = 0;
                    }
                }
                Key::Function(8) if kind == Info::Trace => {
                    follows ^= true;
                    if follows {
                        page.place.selected = page.shown.len().saturating_sub(1);
                    }
                }
                Key::Function(9) if kind == Info::Trace => {
                    stopped ^= true;
                    bar[3].1 = if stopped {
                        "Resume Tracing "
                    } else {
                        "Stop Tracing   "
                    };
                }
                _ => (),
            }
        };
        self.trace = None;
        self.still = None;
        self.next = std::time::Instant::now();
        // The list has another order by now.
        if self.following.is_none() {
            self.mark(true);
        }
        end
    }

    fn draw_page(&mut self, page: &mut Page, bar: Bar) -> Result<(), End> {
        self.grid.clear(self.theme.get(El::Screen));
        let cols = self.grid.cols;
        let mut title = page.title.clone();
        if title.chars().count() > cols {
            title = title.chars().take(cols.saturating_sub(3)).collect();
            title += "...";
        }
        let look = self.theme.get(El::Caption);
        self.grid.text(0, 0, cols, &title, look);
        let look = self.theme.get(El::Header);
        let end = self.grid.text(1, 0, cols, &page.columns, look);
        self.grid.fill(1, end, cols, ' ', look);
        let rect = Rect {
            row: 2,
            col: 0,
            rows: self.grid.rows.saturating_sub(3),
            cols,
        };
        page.place.fit(page.shown.len(), rect.rows);
        let (text, bar_look) = (self.theme.get(El::Text), self.theme.get(El::Selected));
        let shown = page.shown.iter().enumerate();
        for (n, &line) in shown.skip(page.place.top).take(rect.rows) {
            let row = rect.row + n - page.place.top;
            let line = Line::new(&page.lines[line], text);
            let bar = (n == page.place.selected).then_some(bar_look);
            panel::row(&mut self.grid, row, rect, &line, page.place.left, bar);
        }
        let cursor = match self.draw_typed(&page.finder) {
            None => {
                let end = self.draw_bar(bar);
                self.end_bar(end);
                None
            }
            cursor => cursor,
        };
        self.paint(cursor)
    }

    pub fn help(&mut self) -> Result<(), End> {
        let lines = self.help_lines();
        let mut top = 0;
        self.still = Some(Duration::from_secs(60));
        let end = loop {
            let rows = self.grid.rows;
            let whole = lines.len() <= rows;
            let room = if whole { rows } else { rows.saturating_sub(1) };
            top = top.min(lines.len().saturating_sub(room));
            self.grid.clear(self.theme.get(El::Screen));
            for (n, line) in lines.iter().skip(top).take(room).enumerate() {
                self.grid.line(n, 0, self.grid.cols, line, 0);
            }
            if !whole {
                let look = self.theme.get(El::HelpKey);
                let text = "The arrows show the rest. Any other key returns.";
                self.grid.text(room, 0, self.grid.cols, text, look);
            }
            if let Err(end) = self.paint(None) {
                break Err(end);
            }
            match self.event() {
                Err(end) => break Err(end),
                Ok(Event::Redraw) => (),
                Ok(Event::Wheel(true) | Event::Key(Key::Up)) if !whole => {
                    top = top.saturating_sub(1)
                }
                Ok(Event::Wheel(false) | Event::Key(Key::Down)) if !whole => top += 1,
                Ok(Event::Key(Key::PageUp)) if !whole => top = top.saturating_sub(room),
                Ok(Event::Key(Key::PageDown)) if !whole => top += room,
                Ok(_) => break Ok(()),
            }
        };
        self.still = None;
        self.next = std::time::Instant::now();
        end
    }

    fn help_lines(&self) -> Vec<Line> {
        let look = |part| self.theme.get(part);
        let (key, text) = (look(El::HelpKey), look(El::Text));
        let mut lines = vec![
            Line::new(
                concat!("htop (Wonderland) ", env!("CARGO_PKG_VERSION")),
                key,
            ),
            Line::new("Its manual page, htop(1), says more.", key),
            Line::default(),
        ];
        let detailed: &[(&str, El)] = match self.settings.on(Opt::DetailedCpuTime) {
            false => &[("guest", El::CpuGuest)],
            true => &[
                ("irq", El::CpuIrq),
                ("soft-irq", El::CpuSoftIrq),
                ("steal", El::CpuGuest),
                ("guest", El::CpuGuest),
                ("wait", El::CpuWait),
            ],
        };
        let processor = [
            ("low", El::CpuNice),
            ("normal", El::CpuUser),
            ("kernel", El::CpuSystem),
        ];
        let processor = [&processor, detailed].concat();
        type Bar<'a> = (&'a str, &'a [(&'a str, El)], &'a str);
        let bars: [Bar; 3] = [
            ("CPU usage bar: ", &processor, "used%"),
            (
                "Memory bar:    ",
                &[
                    ("used", El::MemoryUsed),
                    ("shared", El::MemoryShared),
                    ("compressed", El::Compressed),
                    ("buffers", El::Buffers),
                    ("cache", El::Cache),
                ],
                "used/total",
            ),
            (
                "Swap bar:      ",
                &[
                    ("used", El::SwapUsed),
                    ("cache", El::Cache),
                    ("frontswap", El::Compressed),
                ],
                "used/total",
            ),
        ];
        for (name, parts, value) in bars {
            let mut line = Line::new(name, text);
            line.push("[", look(El::Border));
            for (n, (part, color)) in parts.iter().enumerate() {
                if n > 0 {
                    line.push("/", text);
                }
                line.push(part, look(*color));
            }
            let used = line.0.len() + value.len();
            line.push(&" ".repeat((name.len() + 57).saturating_sub(used)), text);
            line.push(value, look(El::BarText));
            line.push("]", look(El::Border));
            lines.push(line);
        }
        lines.push(Line::default());
        lines.push(Line::new(
            "The setup screen has other meters, and other looks for these.",
            text,
        ));
        lines.push(Line::default());
        let states = [
            ("R", El::Running, "runs"),
            ("S", El::Shadow, "sleeps"),
            ("t", El::Running, "stopped or traced"),
            ("Z", El::Blocked, "zombie"),
            ("D", El::Blocked, "waits for a disk"),
        ];
        let mut line = Line::new("State of a process:", text);
        for (n, (state, color, about)) in states.into_iter().enumerate() {
            line.push(if n > 0 { ", " } else { " " }, text);
            line.push(state, look(color));
            line.push(&format!(" {about}"), text);
        }
        lines.extend([line, Line::default()]);
        // What these keys show or change is only there on Linux and Breenix.
        const LINUX: [&str; 8] = ["O:", "K:", "a:", "i:", "x:", "Y:", "S-F7 }:", "S-F8 {:"];
        let there = |keys: &str| !self.settings.native || !LINUX.contains(&keys);
        let side = |n: usize| {
            let mut side = KEYS.map(|row| row[n]).to_vec();
            side.retain(|(keys, _)| there(keys));
            side.resize(KEYS.len(), ("", ""));
            side
        };
        for (left, right) in side(0).into_iter().zip(side(1)) {
            let mut line = Line::default();
            for (keys, about) in [left, right] {
                let width = if line.0.is_empty() {
                    9
                } else {
                    51 - line.0.len()
                };
                line.push(&format!("{keys:>width$}"), key);
                line.push(&format!(" {about:<32}"), text);
            }
            lines.push(line);
        }
        lines.push(Line::default());
        lines.push(Line::new("Any key returns to the list.", key));
        lines
    }

    /// Draw the row in which text is typed, and give the place of the cursor.
    pub fn draw_typed(&mut self, finder: &Finder) -> Option<(usize, usize)> {
        let (bar, text) = finder.bar()?;
        let col = self.draw_bar(bar);
        let failed = finder.typing == Some(Typing::Search) && !finder.found && !text.is_empty();
        let look = self.theme.get(if failed {
            El::SearchFailed
        } else {
            El::FunctionBar
        });
        let (row, cols) = (self.grid.rows.saturating_sub(1), self.grid.cols);
        // The end of a long text is what is typed.
        let skip = text
            .chars()
            .count()
            .saturating_sub(cols.saturating_sub(col + 1));
        let col = self.grid.line(row, col, cols, &Line::new(text, look), skip);
        self.end_bar(col);
        Some((row, col.min(cols.saturating_sub(1))))
    }
}

/// What each key does, for the help.
const KEYS: [[(&str, &str); 2]; 19] = [
    [
        ("Arrows:", "move in the list"),
        ("Tab S-Tab:", "next or previous screen"),
    ],
    [
        ("Digits:", "go to a process ID"),
        ("Space:", "tag a process"),
    ],
    [
        ("F3 /:", "search for a name"),
        ("c:", "tag a process and all below it"),
    ],
    [
        ("F4 \\:", "show only what has a name"),
        ("U:", "untag all processes"),
    ],
    [("F5 t:", "tree of processes"), ("F9 k:", "send a signal")],
    [
        ("+ - *:", "fold a branch, or all"),
        ("F7 ]:", "raise the priority (root only)"),
    ],
    [
        ("F6 > .:", "choose the column to sort by"),
        ("F8 [:", "lower the priority (nice)"),
    ],
    [
        ("N P M T:", "sort by ID, CPU, memory, time"),
        ("S-F7 }:", "raise that of the autogroup"),
    ],
    [
        ("I:", "turn the order round"),
        ("S-F8 {:", "lower that of the autogroup"),
    ],
    [
        ("F:", "keep the bar on this process"),
        ("a:", "choose the processors it uses"),
    ],
    [
        ("u:", "processes of one user"),
        ("i:", "set the priority for disks"),
    ],
    [
        ("H:", "hide or show threads"),
        ("Y:", "set the scheduling policy"),
    ],
    [
        ("K:", "hide or show kernel threads"),
        ("e:", "show the environment"),
    ],
    [
        ("O:", "hide or show containers"),
        ("l:", "list open files (lsof)"),
    ],
    [("p:", "paths of programs"), ("x:", "list locks on files")],
    [
        ("m:", "merged command"),
        ("s:", "trace system calls (strace)"),
    ],
    [("Z:", "pause"), ("w:", "show the whole command")],
    [("#:", "hide or show the meters"), ("F2 C S:", "setup")],
    [("^L:", "refresh now"), ("F10 q:", "quit")],
];

/// What to say when a program that a page needs does not run.
fn missing(program: &str, e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => format!(
            "Could not execute '{program}'. Please make sure it is available in your $PATH."
        ),
        _ => format!("Could not execute '{program}': {}", bu_diag::file_error(e)),
    }
}

/// strace(1) at work on a process, whose lines come as it writes them.
pub struct Trace {
    child: Child,
    lines: mpsc::Receiver<String>,
}
impl Trace {
    fn start(mut command: Command, pid: u32) -> io::Result<Self> {
        let (mut reader, writer) = io::pipe()?;
        command
            .args(["-T", "-tt", "-s", "512", "-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer);
        bu_sys::preserve_sigpipe(&mut command);
        let child = command.spawn()?;
        // The command holds the other end of the pipe.
        drop(command);
        let (sender, lines) = mpsc::sync_channel(QUEUE);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(&mut reader);
            let mut line = Vec::new();
            // Nobody takes the lines while the terminal is slow. This goes on reading all the
            // same, because the traced process would stand still.
            let mut lost = 0;
            let send = |text| match sender.try_send(text) {
                Err(TrySendError::Full(_)) => Some(false),
                Err(TrySendError::Disconnected(_)) => None,
                Ok(()) => Some(true),
            };
            // A line can be long, but not without an end.
            while let Ok(1..) = (&mut reader).take(65536).read_until(b'\n', &mut line) {
                let text = crate::process::decode(line.trim_ascii_end());
                line.clear();
                if lost > 0 {
                    match send(format!("({lost} lines came too fast to be shown)")) {
                        None => break,
                        Some(true) => lost = 0,
                        Some(false) => (),
                    }
                }
                match send(text) {
                    None => break,
                    Some(true) => (),
                    Some(false) => lost += 1,
                }
            }
        });
        Ok(Self { child, lines })
    }
}
impl Drop for Trace {
    /// strace lets go of the process when it is asked to end. It cannot do that while the
    /// process waits for a disk that does not answer. Then the kernel does it, as strace is
    /// killed, and nobody waits for more than a second.
    fn drop(&mut self) {
        for signal in [SIGTERM, SIGKILL] {
            let _ = bu_sys::signal::kill(self.child.id() as i32, signal);
            for _ in 0..50 {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

fn environment(proc: &Proc, pid: u32) -> Vec<String> {
    // A process can make it as long as it likes.
    let raw = match proc.whole_text(format!("{pid}/environ")) {
        Ok(Some(raw)) => raw,
        Ok(None) => {
            return vec!["The environment is longer than any that a program can get.".into()]
        }
        Err(_) => return vec!["Could not read process environment.".into()],
    };
    let mut lines: Vec<String> = raw
        .split(|&b| b == 0)
        .filter(|line| !line.is_empty())
        .map(crate::process::decode)
        .collect();
    lines.sort_unstable();
    lines
}

/// A text in lines of at most `width` characters, which end before a space if they can.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest: Vec<char> = text.chars().collect();
    while rest.len() > width.max(1) {
        let space = rest[1..width.max(1)].iter().rposition(|&c| c == ' ');
        let end = space.map_or(width.max(1), |n| n + 1);
        let next = rest.split_off(end);
        lines.push(rest.into_iter().collect());
        rest = next;
    }
    lines.push(rest.into_iter().collect());
    lines
}

const LOCKS: &str = "   FD TYPE       EXCLUSION  READ/WRITE DEVICE       NODE               START                 END  FILENAME";
/// The locks of proc_pid_fdinfo(5): "lock: 1: FLOCK ADVISORY WRITE 359 00:13:11691 0 EOF".
fn locks(proc: &Proc, pid: u32) -> Vec<String> {
    const UNKNOWN: &str = "Could not determine file locks.";
    let Ok(files) = proc.fd(pid) else {
        return vec![UNKNOWN.into()];
    };
    let mut lines = Vec::new();
    // macOS and FreeBSD do not tell, nor does a kernel without these records.
    let mut told = files.is_empty() && !proc.native();
    for (fd, name) in files {
        let Ok(info) = proc.record(format!("{pid}/fdinfo/{fd}")) else {
            continue;
        };
        told = !proc.native();
        let info = String::from_utf8_lossy(&info);
        for lock in info.lines().filter_map(|l| l.strip_prefix("lock:")) {
            let words: Vec<&str> = lock.split_whitespace().collect();
            let [_, kind, exclusion, access, _, file, start, end] = words[..] else {
                continue;
            };
            let mut file = file.split(':');
            let mut hex = || u64::from_str_radix(file.next()?, 16).ok();
            let (major, minor) = (hex().unwrap_or(0), hex().unwrap_or(0));
            let node = file.next().unwrap_or_default();
            // The two numbers of a device in one, as makedev(3) puts them.
            let device = minor & 0xff | (major & 0xfff) << 8 | (minor & !0xff) << 12;
            let end = if end == "EOF" { "<END OF FILE>" } else { end };
            let name = crate::process::decode(name.as_os_str().as_encoded_bytes());
            let mut line = format!("{fd:5} {kind:<10} {exclusion:<10} {access:<10} ");
            let _ = write!(
                line,
                "{device:>#6x} {node:>10} {start:>19} {end:>19}  {name}"
            );
            lines.push(line);
        }
    }
    if !told {
        lines.push(UNKNOWN.into());
    } else if lines.is_empty() {
        lines.push("No locks have been found for the selected process.".into());
    }
    lines
}

/// The titles while there is no file to measure the columns by.
const FILES: &str = "   FD TYPE    MODE DEVICE           SIZE     OFFSET       NODE  NAME";
/// The open files of a process, from the output of lsof(8) in fields.
fn files(pid: u32, saved: bool) -> (String, Vec<String>) {
    let mut command = match program("lsof") {
        Ok(_) if saved => return (FILES.into(), vec![SAVED.into()]),
        Ok(command) => command,
        Err(e) => return (FILES.into(), vec![missing("lsof", &e)]),
    };
    command
        .args(["-P", "-o", "-p", &pid.to_string(), "-F"])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    bu_sys::preserve_sigpipe(&mut command);
    let output = match output(&mut command, Duration::from_secs(10)) {
        Ok(output) => output,
        Err(e) => return (FILES.into(), vec![missing("lsof", &e)]),
    };
    let mut files: Vec<[String; 8]> = Vec::new();
    for line in output.split(|&b| b == b'\n') {
        let Some((&field, value)) = line.split_first() else {
            continue;
        };
        if field == b'f' {
            files.push(Default::default());
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if let Some(n) = b"ftaDsoin".iter().position(|&f| f == field) {
            let value = crate::process::decode(value);
            file[n] = value.strip_prefix("0t").unwrap_or(&value).trim().into();
        }
    }
    if files.is_empty() {
        return (FILES.into(), vec!["Failed listing open files.".into()]);
    }
    let width = |n: usize| files.iter().map(|f| f[n].len()).max().unwrap_or(0).max(8);
    let [size, offset, node] = [4, 5, 6].map(width);
    let titles = format!(
        "   FD TYPE    MODE DEVICE {:>size$} {:>offset$} {:>node$}  NAME",
        "SIZE", "OFFSET", "NODE"
    );
    let line = |[fd, kind, mode, device, s, o, i, name]: &[String; 8]| {
        format!(
            "{fd:>5} {kind:<7} {mode:<4} {device:>6} {s:>size$} {o:>offset$} {i:>node$}  {name}"
        )
    };
    let mut lines: Vec<String> = files.iter().map(line).collect();
    lines.sort_unstable();
    (titles, lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_wrapped_before_a_space() {
        assert_eq!(wrap("one two three", 8), ["one two", " three"]);
        assert_eq!(wrap("abcdefgh ij", 4), ["abcd", "efgh", " ij"]);
        assert_eq!(wrap("", 4), [""]);
        assert_eq!(wrap("ab", 0), ["a", "b"]);
    }
}
