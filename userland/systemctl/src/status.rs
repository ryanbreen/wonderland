//! The state of a service, its processes, and the last lines of its log.
use crate::{named, overall, Named, Options};
use bu_journal::{Ask, Entry, Journal, Look, INIT, STORE};
use bu_service::{Exit, Service, System};
use std::io::{self, Write};

/// What turns init's times into those of a calendar. The files of another system have no such time.
pub struct Clock {
    /// The time when the monotonic clock was 0.
    zero: Option<u64>,
    now: u64,
}

impl Clock {
    pub fn new(options: &Options) -> Self {
        let now = bu_service::now();
        let monotonic = bu_sys::klog::monotonic()
            .ok()
            .filter(|_| options.root.is_none());
        let past = monotonic.map(|at| at.tv_sec as u64 * 1000 + at.tv_nsec as u64 / 1_000_000);
        Self {
            zero: past.map(|past| now.saturating_sub(past)),
            now,
        }
    }
    pub fn wall(&self, at: u64) -> Option<u64> {
        self.zero.map(|zero| zero + at)
    }
    fn since(&self, options: &Options, at: u64) -> String {
        let at = self.wall(at).filter(|_| at > 0);
        at.map_or(String::new(), |at| {
            let ago = bu_service::ago(self.now.saturating_sub(at));
            format!(" since {}; {ago}", options.stamp(at))
        })
    }
}

/// Colors for a terminal.
struct Paint(bool);
impl Paint {
    fn state(&self, active: &str, text: &str) -> String {
        let color = match active {
            _ if !self.0 => return text.into(),
            "active" => "0;1;32",
            "failed" => "0;1;31",
            "inactive" => return text.into(),
            _ => "0;1;38:5:185",
        };
        format!("\x1b[{color}m{text}\x1b[0m")
    }
}

fn names(signal: i32) -> String {
    let name = bu_sys::Signal::from_number(signal).map(|signal| signal.name().to_owned());
    name.unwrap_or_else(|| signal.to_string())
}

fn ended(exit: Option<Exit>) -> String {
    match exit {
        Some(Exit::Code(0)) => "code=exited, status=0/SUCCESS".into(),
        Some(Exit::Code(1)) => "code=exited, status=1/FAILURE".into(),
        Some(Exit::Code(code)) => format!("code=exited, status={code}"),
        Some(Exit::Signal(signal)) => format!("code=killed, signal={}", names(signal)),
        Some(Exit::Refused) => "the program did not start".into(),
        None => "it has ended".into(),
    }
}

pub fn status(options: &Options, system: &System, words: &[&str]) -> io::Result<u8> {
    if words.is_empty() {
        return summary(options, system);
    }
    // A number is a process, and belongs to the service whose session it is in.
    let mut found = Vec::new();
    for word in words {
        let Ok(pid) = word.parse::<u32>() else {
            found.extend(named(system, &[word]));
            continue;
        };
        let Some(session) = i32::try_from(pid)
            .ok()
            .and_then(|pid| bu_sys::shell::session_of(pid).ok())
        else {
            bu_sys::eprintln!("PID {pid} doesn't exist or is already gone.");
            return Ok(1);
        };
        let own = |s: &&Service| {
            s.run
                .as_ref()
                .is_some_and(|run| run.pid > 0 && run.pid as i32 == session)
        };
        match system.services.iter().find(own) {
            Some(service) => found.push(Named::Found(service)),
            None => {
                bu_sys::eprintln!("PID {pid} is not a process of a service.");
                return Ok(1);
            }
        }
    }
    let mut result = 0;
    let mut services: Vec<&Service> = Vec::new();
    for name in &found {
        match name {
            Named::Missing(unit) => {
                bu_sys::eprintln!("Unit {unit} could not be found.");
                result = 4;
            }
            Named::Found(service) if !services.iter().any(|s| s.name == service.name) => {
                services.push(service)
            }
            Named::Found(_) => {}
        }
    }
    if services.is_empty() {
        return Ok(result);
    }
    let mut logs = Logs::open(options)?;
    let paint = Paint(bu_page::colors());
    let clock = Clock::new(options);
    let mut text = Vec::new();
    for (index, service) in services.iter().enumerate() {
        if index > 0 {
            text.push(b'\n');
        }
        one(&mut text, options, system, service, &clock, &paint)?;
        logs.last(&mut text, options, &service.name)?;
        if service.active().active != "active" && result == 0 {
            result = 3;
        }
    }
    bu_page::show(options.pager, |out| out.write_all(&text))?;
    if logs.denied {
        bu_sys::eprintln!(
            "Warning: some journal files were not opened due to insufficient permissions."
        );
    }
    Ok(result)
}

/// What `status` shows of init's table and of the logs, among units with files.
pub struct Table {
    options: Options,
    system: System,
    logs: Logs,
}

impl Table {
    pub fn open(options: Options) -> io::Result<Self> {
        Ok(Self {
            system: System::read(options.root())?,
            logs: Logs::open(&options)?,
            options,
        })
    }
    /// A service of the table.
    pub fn service(&self, name: &str) -> io::Result<String> {
        let service = self.system.find(name).ok_or(io::ErrorKind::NotFound)?;
        let clock = Clock::new(&self.options);
        let paint = Paint(bu_page::colors());
        let mut out = Vec::new();
        one(
            &mut out,
            &self.options,
            &self.system,
            service,
            &clock,
            &paint,
        )?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
    /// The last lines of a log, with an empty one before them.
    pub fn log(&mut self, name: &str) -> io::Result<String> {
        let mut out = Vec::new();
        self.logs.last(&mut out, &self.options, name)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
    /// Whether this user may not read some of the logs.
    pub fn denied(&self) -> bool {
        self.logs.denied
    }
}

fn one(
    out: &mut Vec<u8>,
    options: &Options,
    system: &System,
    service: &Service,
    clock: &Clock,
    paint: &Paint,
) -> io::Result<()> {
    let active = service.active();
    let run = service.run.clone().unwrap_or_default();
    let mark = match active.active {
        "failed" => "×",
        "inactive" => "○",
        _ => "●",
    };
    let command = crate::safe(service.command());
    let dash = if command.is_empty() { "" } else { " - " };
    let line = format!(
        "{} {}{dash}{command}",
        paint.state(active.active, mark),
        service.unit()
    );
    writeln!(out, "{}", fit(options, &line))?;
    let mut add = |label: &str, value: String| {
        writeln!(out, "{}", fit(options, &format!("{label:>11}: {value}")))
    };
    match &service.definition {
        Some(d) => add(
            "Loaded",
            format!(
                "loaded ({}; {}; preset: enabled)",
                crate::safe(&d.file),
                service.enablement()
            ),
        )?,
        None => add(
            "Loaded",
            "not-found (it is no longer in /etc/breenix/services)".into(),
        )?,
    }
    let result = service.result();
    let result = if result == "success" {
        String::new()
    } else {
        format!(" (Result: {result})")
    };
    let word = match active.active {
        "failed" => "failed".into(),
        word => format!("{word} ({})", active.sub),
    };
    let state = paint.state(active.active, &word);
    if service.run.is_some() {
        add(
            "Active",
            format!("{state}{result}{}", clock.since(options, run.since)),
        )?;
    } else if system.running {
        add("Active", format!("{state}: init runs without it"))?;
    } else {
        add("Active", state)?;
    }
    if run.state == "waiting" {
        let waits: Vec<_> = run
            .needs
            .iter()
            .filter(|need| !system.holds(need))
            .map(String::as_str)
            .collect();
        add("Waiting", format!("for {}", waits.join(", ")))?;
    }
    if ["backoff", "crash-loop"].contains(&&*run.state) {
        let left = clock
            .wall(run.next)
            .map(|at| format!("in {}, ", bu_service::left(at.saturating_sub(clock.now))));
        add(
            "Restart",
            format!(
                "{}after {} quick failures",
                left.unwrap_or_default(),
                run.quick_failures
            ),
        )?;
    }
    if run.pid > 0 {
        let comm = bu_proc::Proc::new("/")
            .stat(run.pid)
            .ok()
            .filter(|_| options.root.is_none());
        let comm = comm.map_or(String::new(), |stat| {
            format!(" ({})", crate::safe(&String::from_utf8_lossy(&stat.comm)))
        });
        add("Main PID", format!("{}{comm}", run.pid))?;
        if options.root.is_none() {
            processes(out, options, run.pid)?;
        }
    } else if run.starts > 0 {
        let length = run
            .started
            .zip(run.ended)
            .filter(|_| active.active != "active");
        if let Some((started, ended)) = length {
            add("Duration", bu_service::span(ended.saturating_sub(started)))?;
        }
        let pid = run.main.map_or(String::new(), |pid| format!("{pid} "));
        let how = ended(run.exit);
        add("Process", format!("{pid}ExecStart={command} ({how})"))?;
        if let Some(pid) = run.main {
            add("Main PID", format!("{pid} ({how})"))?;
        }
    }
    Ok(())
}

/// The processes of the session that init began for the service.
fn processes(out: &mut Vec<u8>, options: &Options, leader: u32) -> io::Result<()> {
    let proc = bu_proc::Proc::new("/");
    let mut list = proc.select(|stat| stat.field(6) == Some(leader.into()))?;
    list.sort_by_key(|stat| stat.pid);
    let lines = list.iter().map(|stat| {
        let words = proc.cmdline(stat.pid).unwrap_or_default();
        let command = String::from_utf8_lossy(&words.join(&b' ')).into_owned();
        let name = format!("[{}]", String::from_utf8_lossy(&stat.comm));
        format!(
            "{} {}",
            stat.pid,
            crate::safe(if command.is_empty() { &name } else { &command })
        )
    });
    let lines: Vec<_> = lines.collect();
    if let Some((last, others)) = lines.split_last() {
        writeln!(out, "  Processes: {}", lines.len())?;
        for line in others {
            writeln!(out, "{}", fit(options, &format!("             ├─{line}")))?;
        }
        writeln!(out, "{}", fit(options, &format!("             └─{last}")))?;
    }
    Ok(())
}

/// Cut a line at the width of the terminal, unless all of it is wanted.
fn fit(options: &Options, line: &str) -> String {
    let columns = bu_page::columns().filter(|_| !options.full && crate::list::terminal());
    // The marks of colors take no room.
    let extra = if line.starts_with('\x1b') || line.contains(": \x1b") {
        15
    } else {
        0
    };
    columns.map_or_else(
        || line.into(),
        |columns| crate::list::shorter(line, columns.max(20) + extra),
    )
}

struct Logs {
    journal: Option<Journal>,
    look: Look,
    denied: bool,
}

impl Logs {
    fn open(options: &Options) -> io::Result<Self> {
        let mut look = Look::new(options.format, crate::zone());
        look.colors = bu_page::colors();
        look.terminal = crate::list::terminal();
        look.width = bu_page::columns().filter(|_| !options.full && look.terminal);
        let folder = bu_service::below(options.root(), bu_journal::LOGS);
        let journal = Some(folder).filter(|folder| folder.is_dir() && options.lines != Some(0));
        let journal = journal.map(|folder| Journal::open(&folder)).transpose()?;
        let denied = journal
            .as_ref()
            .is_some_and(|journal| !journal.denied.is_empty());
        Ok(Self {
            journal,
            look,
            denied,
        })
    }

    /// The last lines about a service since the system started.
    fn last(&mut self, out: &mut Vec<u8>, options: &Options, service: &str) -> io::Result<()> {
        let Some(journal) = &mut self.journal else {
            return Ok(());
        };
        let ask = Ask {
            logs: &|name| [service, INIT, STORE].contains(&name),
            from: None,
            takes: &|entry: &Entry| entry.concerns(&|name| name == service.as_bytes()),
            boot: journal.boots.last().map(|boot| boot.id.clone()),
            back: true,
            most: options.lines.unwrap_or(10),
        };
        let entries: Vec<_> = journal.read(ask)?.collect();
        for text in journal.wrong.drain(..) {
            bu_sys::eprintln!("{}: {}", crate::NAME, crate::safe(&text));
        }
        if !entries.is_empty() {
            out.push(b'\n');
        }
        let mut last_first = entries.iter().rev();
        last_first.try_for_each(|entry| self.look.show(out, entry))
    }
}

/// The system as a whole.
fn summary(options: &Options, system: &System) -> io::Result<u8> {
    let (state, failed) = overall(system);
    let host = bu_sys::system_fields()
        .ok()
        .filter(|_| options.root.is_none());
    let host = host.map_or_else(
        || options.root().display().to_string(),
        |f| f[1].to_string_lossy().into_owned(),
    );
    let paint = Paint(bu_page::colors());
    let active = match state {
        "running" => "active",
        "degraded" => "failed",
        _ => "inactive",
    };
    let loaded = system.services.iter().filter(|s| s.run.is_some()).count();
    let clock = Clock::new(options);
    let mut out = format!("{} {}\n", paint.state(active, "●"), crate::safe(&host));
    out += &format!("    State: {}\n", paint.state(active, state));
    out += &format!("    Units: {loaded} loaded\n");
    out += &format!("   Failed: {failed} units\n");
    if let Some(zero) = clock.zero {
        let ago = bu_service::ago(clock.now.saturating_sub(zero));
        out += &format!("    Since: {}; {ago}\n", options.stamp(zero));
    }
    let running = system
        .services
        .iter()
        .filter_map(|s| s.run.as_ref().filter(|run| run.pid > 0).map(|run| (s, run)));
    let running: Vec<_> = running.collect();
    out += &format!(" Services: {} running\n", running.len());
    for (index, (service, run)) in running.iter().enumerate() {
        let branch = if index + 1 == running.len() {
            "└─"
        } else {
            "├─"
        };
        let line = format!(
            "           {branch}{} {} {}",
            service.unit(),
            run.pid,
            crate::safe(service.command())
        );
        out += &(fit(options, &line) + "\n");
    }
    bu_page::show(options.pager, |to| to.write_all(out.as_bytes()))?;
    Ok(0)
}
