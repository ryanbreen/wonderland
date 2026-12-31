//! The state of units and of the whole system, for people.
use super::{
    fail, lists,
    log::Log,
    manager::{changed_on_disk, refused, Manager, Properties},
    page, times, Did, Options,
};
use crate::safe;
use bu_dbus::Value;
use std::{collections::BTreeMap, process::Command};

/// Colors, if the output has them.
pub struct Paint(bool);

impl Paint {
    pub fn new() -> Self {
        Self(bu_page::colors())
    }
    pub fn on(&self) -> bool {
        self.0
    }
    pub fn state(&self, active: &str, text: &str) -> String {
        let color = match active {
            _ if !self.0 => return text.into(),
            "active" | "reloading" | "refreshing" => "0;1;32",
            "failed" => "0;1;31",
            "inactive" | "maintenance" => return text.into(),
            _ => "0;1;38:5:185",
        };
        format!("\x1b[{color}m{text}\x1b[0m")
    }
}

/// The sign for a state, whose form tells it without colors too.
pub fn mark(active: &str) -> &'static str {
    match (active, super::unicode()) {
        ("inactive" | "maintenance", true) => "○",
        ("failed", true) => "×",
        ("reloading" | "refreshing", true) => "↻",
        (_, true) => "●",
        ("failed", false) => "x",
        ("reloading" | "refreshing", false) => "~",
        ("inactive" | "maintenance", false) => "*",
        (_, false) => "*",
    }
}

pub fn hostname() -> String {
    let fields = bu_sys::system_fields().ok();
    fields.map_or("localhost".into(), |f| f[1].to_string_lossy().into_owned())
}

/// A size as `564K` or `40.7M`.
pub fn size(bytes: u64) -> String {
    let mut unit = 1;
    let mut name = "B";
    for next in ["K", "M", "G", "T", "P", "E"] {
        if bytes / 1024 < unit {
            break;
        }
        (unit, name) = (unit * 1024, next);
    }
    // Ten times the size has room here, for the largest unit is an exbibyte.
    let tenths = u128::from(bytes % unit) * 10 / u128::from(unit);
    match tenths {
        0 => format!("{}{name}", bytes / unit),
        _ => format!("{}.{tenths}{name}", bytes / unit),
    }
}

/// The word for an exit status: by exit(3), and by the table of systemd.exec(5).
fn exit_word(status: i64) -> &'static str {
    const OURS: &[(i64, &str)] = &[
        (0, "SUCCESS"),
        (1, "FAILURE"),
        (200, "CHDIR"),
        (201, "NICE"),
        (202, "FDS"),
        (203, "EXEC"),
        (204, "MEMORY"),
        (205, "LIMITS"),
        (206, "OOM_ADJUST"),
        (207, "SIGNAL_MASK"),
        (208, "STDIN"),
        (209, "STDOUT"),
        (210, "CHROOT"),
        (211, "IOPRIO"),
        (212, "TIMERSLACK"),
        (213, "SECUREBITS"),
        (214, "SETSCHEDULER"),
        (215, "CPUAFFINITY"),
        (216, "GROUP"),
        (217, "USER"),
        (218, "CAPABILITIES"),
        (219, "CGROUP"),
        (220, "SETSID"),
        (221, "CONFIRM"),
        (222, "STDERR"),
        (224, "PAM"),
        (225, "NETWORK"),
        (226, "NAMESPACE"),
        (227, "NO_NEW_PRIVILEGES"),
        (228, "SECCOMP"),
        (229, "SELINUX_CONTEXT"),
        (230, "PERSONALITY"),
        (231, "APPARMOR_PROFILE"),
        (232, "ADDRESS_FAMILIES"),
        (233, "RUNTIME_DIRECTORY"),
        (235, "CHOWN"),
        (236, "SMACK_PROCESS_LABEL"),
        (237, "KEYRING"),
        (238, "STATE_DIRECTORY"),
        (239, "CACHE_DIRECTORY"),
        (240, "LOGS_DIRECTORY"),
        (241, "CONFIGURATION_DIRECTORY"),
        (242, "NUMA_POLICY"),
        (243, "CREDENTIALS"),
        (245, "BPF"),
    ];
    let found = OURS.iter().find(|(known, _)| *known == status);
    found.map_or("", |(_, word)| word)
}

/// The words for si_code of waitid(2).
pub const ENDS: [&str; 7] = [
    "(null)",
    "exited",
    "killed",
    "dumped",
    "trapped",
    "stopped",
    "continued",
];
pub fn signal_word(number: i64) -> String {
    let signal = i32::try_from(number)
        .ok()
        .and_then(bu_sys::Signal::from_number);
    let name = signal.map(|s| s.name().trim_start_matches("SIG").to_owned());
    name.unwrap_or_else(|| number.to_string())
}

/// How a process ended, as `code=exited, status=1/FAILURE`.
fn ended(code: i64, status: i64) -> String {
    let word = usize::try_from(code).ok().and_then(|code| ENDS.get(code));
    let word = word.unwrap_or(&"unknown");
    if code != 1 {
        return format!("code={word}, signal={}", signal_word(status));
    }
    match exit_word(status) {
        "" => format!("code={word}, status={status}"),
        name => format!("code={word}, status={status}/{name}"),
    }
}

/// A command that a unit runs, by its property with that name.
struct Ran<'a> {
    words: Vec<&'a str>,
    pid: u64,
    code: i64,
    status: i64,
}

fn ran(value: &Value) -> Option<Ran<'_>> {
    let parts = value.items();
    let number = |n: usize| {
        let value = parts.get(n)?;
        value.signed().or_else(|| value.number().map(|n| n as i64))
    };
    Some(Ran {
        words: parts.get(1)?.words(),
        pid: parts.get(7)?.number()?,
        code: number(8)?,
        status: number(9)?,
    })
}

const COMMANDS: [&str; 8] = [
    "ExecCondition",
    "ExecStartPre",
    "ExecStart",
    "ExecStartPost",
    "ExecReload",
    "ExecStop",
    "ExecStopPre",
    "ExecStopPost",
];

pub fn status(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let filtered = !o.types.is_empty() || !o.states.is_empty();
    let mut text = String::new();
    let mut result = 0;
    if words.is_empty() && !filtered {
        text = summary(o, &mut manager)?;
        if !o.all {
            page(o, &text)?;
            return Ok(0);
        }
        text.push('\n');
    }
    let mut names = Vec::new();
    if words.is_empty() {
        let mut found = manager.units(&o.states, &[])?;
        found.retain(|row| lists::shown(o, row));
        found.sort_by(lists::order);
        names.extend(found.into_iter().map(|row| row.name));
    }
    let (numbers, others): (Vec<&str>, Vec<&str>) =
        words.iter().partition(|word| word.parse::<u32>().is_ok());
    for word in numbers {
        let pid = word.parse().unwrap_or(0);
        names.push(unit_of(&mut manager, pid)?);
    }
    names.extend(manager.names(o, &others, "service")?);
    let names = manager.with_dependencies(o, names)?;
    let paint = Paint::new();
    let mut log = if o.breenix() { None } else { Log::open(o) };
    let table = o.breenix().then(|| o.table()).transpose()?;
    let table = table.map(crate::status::Table::open).transpose();
    let mut table = table.or_else(|e| {
        fail(format!(
            "Failed to read the logs: {}",
            bu_sys::errno::reason(&e)
        ))
    })?;
    let mut any = false;
    manager.look(&names);
    for name in names {
        let own = match manager.unit_properties(&name) {
            Ok(own) => own,
            Err(e) => return refused("Failed to get properties", &e),
        };
        let active = own.text("ActiveState");
        if own.text("LoadState") == "not-found" && active == "inactive" {
            bu_sys::eprintln!("Unit {} could not be found.", safe(&name));
            result = if result == 0 { 4 } else { result };
            continue;
        }
        if own.is("NeedDaemonReload") && !o.no_warn && !o.quiet {
            changed_on_disk(o, own.text("Id"));
        }
        if !matches!(active, "active" | "reloading" | "refreshing") && result == 0 {
            result = 3;
        }
        if any {
            text.push('\n');
        }
        any = true;
        let id = own.text("Id");
        let stem = id.strip_suffix(".service").unwrap_or(id);
        if let Some(Ok(service)) = table
            .as_ref()
            .filter(|_| !own.text("TableState").is_empty())
            .map(|table| table.service(stem))
        {
            text += &service;
            text += &last(&mut table, stem);
            continue;
        }
        let mut unit = Shown {
            o,
            paint: &paint,
            own: &own,
            out: Vec::new(),
        };
        unit.show(&mut manager);
        for line in unit.out {
            text += &cut(o, &line);
            text.push('\n');
        }
        if let Some(log) = &mut log {
            text += &log.lines(&own);
        }
        // The services of all connections of a socket have one log.
        let stem = match own.text("TriggeredBy") {
            socket if socket.ends_with(".socket") && stem.contains('@') => {
                &stem[..=stem.find('@').unwrap_or(0)]
            }
            _ => stem,
        };
        text += &last(&mut table, stem);
    }
    page(o, &text)?;
    if any && table.is_some_and(|table| table.denied()) && !o.quiet {
        bu_sys::eprintln!(
            "Warning: some journal files were not opened due to insufficient permissions."
        );
    }
    Ok(result)
}

/// The last lines of a log of Breenix's.
fn last(table: &mut Option<crate::status::Table>, name: &str) -> String {
    let lines = table.as_mut().map(|table| {
        table.log(name).unwrap_or_else(|e| {
            bu_sys::eprintln!(
                "Failed to read the log of {}: {}",
                safe(name),
                bu_sys::errno::reason(&e)
            );
            String::new()
        })
    });
    lines.unwrap_or_default()
}

/// The name of the unit that a process belongs to.
pub fn unit_of(manager: &mut Manager, pid: u32) -> Did<String> {
    let found = manager.of_process(pid);
    let found = found.and_then(|path| manager.get(&path, "Id"));
    match found {
        Ok(id) => Ok(id.text().unwrap_or_default().to_owned()),
        Err(_)
            if bu_sys::signal::kill(pid as i32, 0).is_err_and(|e| e.raw_os_error() == Some(3)) =>
        {
            fail(format!("PID {pid} doesn't exist or is already gone."))
        }
        Err(e) if e.name() == "NoUnitForPID" => fail(safe(&e.to_string())),
        Err(e) => refused(format!("Failed to get unit for PID {pid}"), &e),
    }
}

/// Cuts a line at the edge of the terminal, but for what colors take.
fn cut(o: &Options, line: &str) -> String {
    let columns = bu_page::columns().filter(|_| !o.full && crate::list::terminal());
    let Some(columns) = columns else {
        return line.into();
    };
    let mut hidden = 0;
    let mut inside = false;
    for c in line.chars() {
        inside |= c == '\x1b';
        hidden += usize::from(inside);
        inside &= c != 'm';
    }
    crate::list::shorter(line, columns.max(20) + hidden)
}

struct Shown<'a> {
    o: &'a Options,
    paint: &'a Paint,
    own: &'a Properties,
    out: Vec<String>,
}

impl Shown<'_> {
    fn add(&mut self, label: &str, value: impl AsRef<str>) {
        self.out.push(format!("{label:>11}: {}", value.as_ref()));
    }
    /// Values below each other, with one label.
    fn all(&mut self, label: &str, values: impl IntoIterator<Item = String>) {
        for (n, value) in values.into_iter().enumerate() {
            if n == 0 {
                self.add(label, value);
            } else {
                self.out.push(format!("{:13}{value}", ""));
            }
        }
    }
    fn process(&self, pid: u64) -> String {
        // The numbers of another system are not those of this one.
        if self.o.far() {
            return String::new();
        }
        let proc = bu_proc::Proc::new("/");
        let stat = u32::try_from(pid).ok().and_then(|pid| proc.stat(pid).ok());
        stat.map_or(String::new(), |stat| {
            format!(" ({})", safe(&String::from_utf8_lossy(&stat.comm)))
        })
    }

    fn show(&mut self, manager: &mut Manager) {
        let own = self.own;
        let active = own.text("ActiveState");
        let id = own.text("Id");
        let mut line = format!("{} {}", self.paint.state(active, mark(active)), safe(id));
        let description = own.text("Description");
        if !description.is_empty() && description != id {
            line += &format!(" - {}", safe(description));
        }
        self.out.push(line);
        let following = own.text("Following");
        if !following.is_empty() {
            self.add(
                "Follows",
                format!("unit currently follows state of {}", safe(following)),
            );
        }
        self.loaded();
        self.active();
        let job = own.items("Job").first().and_then(Value::number);
        if let Some(job) = job.filter(|&job| job > 0) {
            self.add("Job", job.to_string());
        }
        let ends = [
            (
                "ActiveEnterTimestampMonotonic",
                "ActiveExitTimestampMonotonic",
            ),
            (
                "InactiveExitTimestampMonotonic",
                "InactiveEnterTimestampMonotonic",
            ),
        ];
        let [(from, to), _] = ends;
        if matches!(active, "inactive" | "failed") {
            if let (Some(from), Some(to)) = (own.time(from), own.time(to)) {
                if to > from {
                    self.add("Duration", times::span(to - from, 1000));
                }
            }
        }
        if let Some(Value::Bytes(id)) = own.get("InvocationID") {
            if !id.is_empty() {
                self.add(
                    "Invocation",
                    id.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                );
            }
        }
        if id.ends_with(".timer") {
            let next = lists::next(own);
            let now = times::now();
            self.add(
                "Trigger",
                next.map_or("n/a".into(), |at| {
                    format!("{}; {}", self.o.stamp.show(at), times::away(at, now))
                }),
            );
        }
        for (label, property) in [("Triggers", "Triggers"), ("TriggeredBy", "TriggeredBy")] {
            let mut lines = Vec::new();
            for name in own.words(property) {
                let state = manager.active(name).unwrap_or("inactive".into());
                // What is triggered has the same sign in every state.
                let sign = match property {
                    "Triggers" => super::dot(),
                    _ => mark(&state),
                };
                lines.push(format!("{} {}", self.paint.state(&state, sign), safe(name)));
            }
            self.all(label, lines);
        }
        for (label, property) in [
            ("Device", "SysFSPath"),
            ("Where", "Where"),
            ("What", "What"),
        ] {
            let value = own.text(property);
            if !value.is_empty() {
                self.add(label, safe(value));
            }
        }
        self.conditions();
        self.all("Docs", own.words("Documentation").into_iter().map(safe));
        let listens = own.items("Listen").iter().filter_map(|pair| {
            let [kind, place] = pair.items() else {
                return None;
            };
            Some(format!("{} ({})", safe(place.text()?), safe(kind.text()?)))
        });
        let listens: Vec<_> = listens.collect();
        self.all("Listen", listens);
        if own.is("Accept") {
            let count = |name: &str| own.number(name).unwrap_or(0);
            let (all, now) = (count("NAccepted"), count("NConnections"));
            self.add("Accepted", format!("{all}; Connected: {now};"));
        }
        self.processes();
        self.costs();
        let away: Vec<_> = own.words("NotInForce").into_iter().map(safe).collect();
        if !away.is_empty() {
            self.add("Not held", away.join(", "));
        }
        self.tree(manager);
    }

    fn loaded(&mut self) {
        let own = self.own;
        let load = own.text("LoadState");
        let why = own.items("LoadError").get(1).and_then(Value::text);
        let why = why.unwrap_or_default();
        // What a generator made a unit from tells more than the unit.
        let path = match own.text("SourcePath") {
            "" => own.text("FragmentPath"),
            path => path,
        };
        let value = if load != "loaded" && !why.is_empty() {
            format!(
                "{} (Reason: {})",
                self.paint.state("failed", load),
                safe(why)
            )
        } else if path.is_empty() {
            load.into()
        } else {
            let state = own.text("UnitFileState");
            let mut inside = safe(path);
            if !state.is_empty() {
                inside += &format!("; {state}");
                let preset = own.text("UnitFilePreset");
                let fixed = ["static", "alias", "generated", "transient"].contains(&state);
                if !fixed && !preset.is_empty() {
                    inside += &format!("; preset: {preset}");
                }
            }
            format!("{load} ({inside})")
        };
        self.add("Loaded", value);
        if own.is("Transient") {
            self.add("Transient", "yes");
        }
        let mut folders: Vec<(&str, Vec<String>)> = Vec::new();
        for path in own.words("DropInPaths") {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            match folders.last_mut() {
                Some((last, names)) if *last == folder => names.push(safe(name)),
                _ => folders.push((folder, vec![safe(name)])),
            }
        }
        let branch = if super::unicode() { "└─" } else { "`-" };
        let lines = folders
            .into_iter()
            .flat_map(|(folder, names)| [safe(folder), format!("{branch}{}", names.join(", "))]);
        let lines: Vec<_> = lines.collect();
        self.all("Drop-In", lines);
    }

    fn active(&mut self) {
        let own = self.own;
        let (active, sub) = (own.text("ActiveState"), own.text("SubState"));
        let result = own.text("Result");
        let mut word = active.to_owned();
        if sub != active && !sub.is_empty() {
            word += &format!(" ({sub})");
        }
        if !matches!(result, "" | "success") {
            word += &format!(" (Result: {result})");
        }
        if own.text("FreezerState") == "frozen" {
            word += " (frozen)";
        }
        let since = match active {
            "active" | "reloading" | "refreshing" => "ActiveEnterTimestamp",
            "inactive" | "failed" => "InactiveEnterTimestamp",
            "activating" => "InactiveExitTimestamp",
            _ => "ActiveExitTimestamp",
        };
        let state = word.clone();
        word = self.paint.state(active, &state);
        if let Some(at) = own.time(since) {
            word += &format!(
                " since {}; {}",
                self.o.stamp.show(at),
                times::away(at, times::now())
            );
        }
        self.add("Active", word);
    }

    /// What kept a unit from its last start.
    fn conditions(&mut self) {
        let own = self.own;
        for (label, result, time, list) in [
            (
                "Condition",
                "ConditionResult",
                "ConditionTimestamp",
                "Conditions",
            ),
            ("Assert", "AssertResult", "AssertTimestamp", "Asserts"),
        ] {
            let Some(at) = own.time(time).filter(|_| !own.is(result)) else {
                continue;
            };
            let ago = times::away(at, times::now());
            let mut lines = vec![format!(
                "start {} unmet at {}; {ago}",
                if label == "Assert" {
                    "assertion"
                } else {
                    "condition"
                },
                self.o.stamp.show(at)
            )];
            // Name, one of several, reversed, parameter, and state, which is below 0 if it failed.
            let failed = own.items(list).iter().filter_map(|one| {
                let [name, one_of, not, parameter, state] = one.items() else {
                    return None;
                };
                let missed = state.signed()? < 0;
                let sign = |on: &Value, sign| if on.truth() == Some(true) { sign } else { "" };
                missed.then(|| {
                    format!(
                        "{}={}{}{} was not met",
                        name.text().unwrap_or_default(),
                        sign(one_of, "|"),
                        sign(not, "!"),
                        safe(parameter.text().unwrap_or_default())
                    )
                })
            });
            let failed: Vec<_> = failed.collect();
            let last = failed.len().saturating_sub(1);
            for (n, one) in failed.into_iter().enumerate() {
                let branch = match (super::unicode(), n == last) {
                    (true, true) => "└─",
                    (true, false) => "├─",
                    (false, true) => "`-",
                    (false, false) => "|-",
                };
                lines.push(format!("{branch} {one}"));
            }
            self.all(label, lines);
        }
    }

    fn processes(&mut self) {
        let own = self.own;
        let number = |name: &str| {
            let value = own.get(name)?;
            value.signed().or_else(|| value.number().map(|n| n as i64))
        };
        for name in COMMANDS {
            for value in own.items(name) {
                let Some(ran) = ran(value).filter(|ran| ran.pid > 0 && ran.code > 0) else {
                    continue;
                };
                self.add(
                    "Process",
                    format!(
                        "{} {name}={} ({})",
                        ran.pid,
                        safe(&ran.words.join(" ")),
                        ended(ran.code, ran.status)
                    ),
                );
            }
        }
        let main = own.number("MainPID").filter(|&pid| pid > 0);
        let control = own.number("ControlPID").filter(|&pid| pid > 0);
        if let Some(pid) = main {
            self.add("Main PID", format!("{pid}{}", self.process(pid)));
        } else if let Some(pid) = own.number("ExecMainPID").filter(|&pid| pid > 0) {
            let code = number("ExecMainCode").unwrap_or(0);
            let status = number("ExecMainStatus").unwrap_or(0);
            if code > 0 {
                self.add("Main PID", format!("{pid} ({})", ended(code, status)));
            }
        }
        if let Some(pid) = control {
            self.add("Cntrl PID", format!("{pid}{}", self.process(pid)));
        }
        let text = own.text("StatusText");
        if !text.is_empty() {
            self.add("Status", format!("\"{}\"", safe(text)));
        }
        if let Some(error) = number("StatusErrno").filter(|&n| n > 0) {
            let word = std::io::Error::from_raw_os_error(error as i32);
            self.add(
                "Error",
                format!("{error} ({})", bu_sys::errno::reason(&word)),
            );
        }
    }

    fn costs(&mut self) {
        let own = self.own;
        let two = |a: &str, b: &str| own.number(a).zip(own.number(b));
        if let Some((read, sent)) = two("IPIngressBytes", "IPEgressBytes") {
            self.add("IP", format!("{} in, {} out", size(read), size(sent)));
        }
        if let Some((read, written)) = two("IOReadBytes", "IOWriteBytes") {
            self.add(
                "IO",
                format!("{} read, {} written", size(read), size(written)),
            );
        }
        if let Some(tasks) = own.number("TasksCurrent") {
            let limit = own.number("TasksMax");
            let limit = limit.map_or(String::new(), |n| format!(" (limit: {n})"));
            self.add("Tasks", format!("{tasks}{limit}"));
        }
        let kept = own.number("NFileDescriptorStore").unwrap_or(0);
        let most = own.number("FileDescriptorStoreMax").unwrap_or(0);
        if kept > 0 || most > 0 {
            self.add("FD Store", format!("{kept} (limit: {most})"));
        }
        self.memory();
        if let Some(ns) = own.number("CPUUsageNSec") {
            self.add("CPU", times::span(ns / 1000, 1000));
        }
    }

    fn memory(&mut self) {
        let own = self.own;
        let set = |name: &str| own.time(name);
        let peak = set("MemoryPeak");
        let Some(now) = own.number("MemoryCurrent") else {
            if let Some(peak) = peak {
                let swap = set("MemorySwapPeak");
                let swap = swap.map_or(String::new(), |n| format!(" (swap: {})", size(n)));
                self.add("Mem peak", format!("{}{swap}", size(peak)));
            }
            return;
        };
        let mut parts = Vec::new();
        for (word, name) in [
            ("min", "MemoryMin"),
            ("low", "MemoryLow"),
            ("high", "MemoryHigh"),
            ("max", "MemoryMax"),
            ("swap max", "MemorySwapMax"),
            ("zswap max", "MemoryZSwapMax"),
        ] {
            if let Some(n) = set(name) {
                parts.push(format!("{word}: {}", size(n)));
            }
        }
        if set("MemoryHigh").or(set("MemoryMax")).is_some() {
            if let Some(n) = set("MemoryAvailable") {
                parts.push(format!("available: {}", size(n)));
            }
        }
        for (word, name) in [
            ("peak", "MemoryPeak"),
            ("swap", "MemorySwapCurrent"),
            ("swap peak", "MemorySwapPeak"),
            ("zswap", "MemoryZSwapCurrent"),
        ] {
            if let Some(n) = set(name) {
                parts.push(format!("{word}: {}", size(n)));
            }
        }
        let parts = match parts.is_empty() {
            true => String::new(),
            false => format!(" ({})", parts.join(", ")),
        };
        self.add("Memory", format!("{}{parts}", size(now)));
    }

    fn tree(&mut self, manager: &mut Manager) {
        let group = self.own.text("ControlGroup");
        if group.is_empty() && !manager.is_init() {
            return;
        }
        let id = self.own.text("Id").to_owned();
        let tree = Group::of(manager, &id, group);
        match tree.processes.len() {
            0 if manager.is_init() => return,
            count if manager.is_init() => self.add("Processes", count.to_string()),
            _ => self.add("CGroup", safe(group)),
        }
        tree.draw(&" ".repeat(13), &mut self.out);
    }
}

/// Processes in a control group, and the groups below it.
#[derive(Default)]
struct Group {
    processes: BTreeMap<u64, String>,
    groups: BTreeMap<String, Group>,
}

impl Group {
    /// The processes of a unit, below the group of it.
    fn of(manager: &mut Manager, unit: &str, top: &str) -> Self {
        let mut tree = Self::default();
        let found = manager.call("GetUnitProcesses", vec![unit.into()]);
        let found = found.unwrap_or_default();
        for process in found.first().map(Value::items).unwrap_or_default() {
            let [group, pid, command] = process.items() else {
                continue;
            };
            let (Some(group), Some(pid)) = (group.text(), pid.number()) else {
                continue;
            };
            let below = group
                .strip_prefix(top.trim_end_matches('/'))
                .unwrap_or(group);
            let mut at = &mut tree;
            // A path has few parts, and no more than that many are drawn.
            for part in below.split('/').filter(|part| !part.is_empty()).take(64) {
                at = at.groups.entry(part.into()).or_default();
            }
            at.processes
                .insert(pid, safe(command.text().unwrap_or_default()));
        }
        tree
    }

    fn draw(&self, edge: &str, out: &mut Vec<String>) {
        let [middle, end, bar] = if super::unicode() {
            ["├─", "└─", "│ "]
        } else {
            ["|-", "`-", "| "]
        };
        let count = self.processes.len() + self.groups.len();
        let width = self
            .processes
            .keys()
            .next_back()
            .map_or(0, |pid| pid.to_string().len());
        let branch = |n: usize| if n + 1 == count { end } else { middle };
        for (n, (pid, command)) in self.processes.iter().enumerate() {
            out.push(format!("{edge}{}{pid:>width$} {command}", branch(n)));
        }
        for (n, (name, group)) in self.groups.iter().enumerate() {
            let n = n + self.processes.len();
            out.push(format!("{edge}{}{}", branch(n), safe(name)));
            let bar = if n + 1 == count { "  " } else { bar };
            group.draw(&format!("{edge}{bar}"), out);
        }
    }
}

/// The system, or the user's manager, as a whole.
fn summary(o: &Options, manager: &mut Manager) -> Did<String> {
    let own = match manager.own() {
        Ok(own) => own,
        Err(e) => return refused("Failed to query system state", &e),
    };
    let paint = Paint::new();
    let state = own.text("SystemState");
    let color = match state {
        "running" => "active",
        "degraded" | "maintenance" => "failed",
        _ => "activating",
    };
    let host = o.host().map_or_else(hostname, str::to_owned);
    let mut out = vec![format!(
        "{} {}",
        paint.state(color, super::dot()),
        safe(&host)
    )];
    let mut add = |label: &str, value: String| out.push(format!("{label:>9}: {value}"));
    let count = |name: &str| own.number(name).unwrap_or(0);
    add("State", paint.state(color, state));
    add(
        "Units",
        format!("{} loaded (incl. loaded aliases)", count("NNames")),
    );
    add("Jobs", format!("{} queued", count("NJobs")));
    add("Failed", format!("{} units", count("NFailedUnits")));
    if let Some(since) = own.time("UserspaceTimestamp") {
        let ago = times::away(since, times::now());
        add("Since", format!("{}; {ago}", o.stamp.show(since)));
    }
    let label = if manager.is_init() {
        "Version"
    } else {
        "systemd"
    };
    add(label, safe(own.text("Version")));
    if !own.text("Tainted").is_empty() {
        add("Tainted", safe(own.text("Tainted")));
    }
    if manager.is_init() {
        let mut tree = Group::default();
        let units = manager.units(&["active".into()], &["*.service".into()])?;
        let units: Vec<_> = units.into_iter().map(|unit| unit.name).collect();
        manager.look(&units);
        for unit in units {
            let own = manager.unit_properties(&unit).unwrap_or_default();
            let below = tree.groups.entry(unit).or_default();
            for pid in own
                .words("Processes")
                .iter()
                .filter_map(|pid| pid.parse().ok())
            {
                let command = super::init::command_of(pid as u32);
                below.processes.insert(pid, safe(&command));
            }
        }
        tree.groups.retain(|_, below| !below.processes.is_empty());
        add("Services", format!("{} running", tree.groups.len()));
        tree.draw(&" ".repeat(11), &mut out);
        let lines = out.iter().map(|line| cut(o, line) + "\n");
        return Ok(lines.collect());
    }
    let group = match own.text("ControlGroup") {
        "" => "/",
        group => group,
    };
    add("CGroup", safe(group));
    let tree = Group::of(manager, "-.slice", group);
    tree.draw(&" ".repeat(11), &mut out);
    let lines = out.iter().map(|line| cut(o, line) + "\n");
    Ok(lines.collect())
}

/// Opens the pages that units name.
pub fn help(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let mut names = Vec::new();
    let mut others = Vec::new();
    for word in words {
        match word.parse() {
            Ok(pid) => names.push(unit_of(&mut manager, pid)?),
            Err(_) => others.push(*word),
        }
    }
    names.extend(manager.names(o, &others, "service")?);
    let mut result = 0;
    for name in names {
        let own = match manager.unit_properties(&name) {
            Ok(own) => own,
            Err(e) => return refused("Failed to get properties", &e),
        };
        if own.text("LoadState") == "not-found" {
            bu_sys::eprintln!("Unit {} could not be found.", safe(&name));
            result = if result == 0 { 4 } else { result };
            continue;
        }
        let pages = own.words("Documentation");
        if pages.is_empty() {
            bu_sys::eprintln!("Documentation for {} not known.", safe(&name));
        }
        for page in pages {
            let Some(page) = page.strip_prefix("man:") else {
                bu_sys::println!("Additional documentation: {}", safe(page));
                continue;
            };
            let (title, section) = match page.trim_end_matches(')').split_once('(') {
                Some((title, section)) => (title, Some(section)),
                None => (page, None),
            };
            if title.starts_with('-') || section.is_some_and(|s| s.starts_with('-')) {
                continue;
            }
            let ran = Command::new("man").args(section).arg(title).status();
            if let Err(e) = ran {
                return fail(format!("Failed to run man: {}", bu_sys::errno::reason(&e)));
            }
        }
    }
    Ok(result)
}

#[test]
fn sizes_are_cut_after_one_digit() {
    for (bytes, text) in [
        (0, "0B"),
        (1023, "1023B"),
        (577_536, "564K"),
        (1_908_736, "1.8M"),
        (104_857_600, "100M"),
        (u64::MAX, "15.9E"),
    ] {
        assert_eq!(size(bytes), text);
    }
}
