//! Breenix's init as the service manager, by units-control(7) of Breenix: its requests, and its
//! answers in the form in which a manager on the bus gives them.
use super::{manager::Row, times};
use bu_dbus::{Error, Properties, Value};
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, PoisonError,
    },
    time::Duration,
};

const SOCKET: &str = "/run/breenix/units.sock";
/// The longest request, with its end.
const LINE: usize = 4096;
/// The longest answer that is read. All units of a system are far below it.
const ANSWER: u64 = 64 << 20;
/// How long a question may take. A job takes as long as it takes.
const TURN: Duration = Duration::from_secs(60);

/// Whether the init here takes unit files. One of an older Breenix has its table alone.
pub fn here() -> bool {
    Path::new(SOCKET).exists()
}

/// A word of a request. A blank, a quote, and a semicolon stand in double quotes.
fn quoted(word: &str) -> Option<String> {
    if word.contains(char::is_control) {
        return None;
    }
    let plain = |c: char| !c.is_whitespace() && !"\"'\\;".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return Some(word.into());
    }
    let word = word.replace('\\', "\\\\").replace('"', "\\\"");
    Some(format!("\"{word}\""))
}

/// The words of a line of an answer.
pub fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&first) = chars.peek() {
        if first == ' ' {
            chars.next();
            continue;
        }
        let mut word = String::new();
        if first == '"' {
            chars.next();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => match chars.next() {
                        Some('n') => word.push('\n'),
                        Some(c) => word.push(c),
                        None => {}
                    },
                    c => word.push(c),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|&c| c != ' ') {
                word.push(c);
            }
        }
        words.push(word);
    }
    words
}

/// The names in as many parts as requests need. Each begins with `head`, and with the word that is
/// meant for all of the names, as the target of add-wants.
fn requests<S: AsRef<str>>(
    head: &str,
    first: Option<&str>,
    names: &[S],
) -> bu_dbus::Result<Vec<String>> {
    let wrong = || Error::Says("InvalidArgs".into(), "Invalid argument".into());
    let mut start = format!("{head} --");
    if let Some(first) = first {
        start = start + " " + &quoted(first).ok_or_else(wrong)?;
    }
    if start.len() + 1 > LINE {
        return Err(wrong());
    }
    let mut all = Vec::new();
    let mut line = start.clone();
    for name in names {
        let word = quoted(name.as_ref()).ok_or_else(wrong)?;
        if start.len() + word.len() + 2 > LINE {
            return Err(wrong());
        }
        if line.len() + word.len() + 2 > LINE {
            all.push(std::mem::replace(&mut line, start.clone()));
        }
        line = line + " " + &word;
    }
    all.push(line);
    Ok(all)
}

/// The name of the error when init has not said anything about what was asked, and the exit status
/// of a command that ends with it. No answer is not a state of a unit.
pub const SILENT: &str = "NoAnswer";
pub const NO_ANSWER: u8 = 75;
/// Why init gave no answer. The rest of the command does not wait for it again.
static LOST: Mutex<Option<String>> = Mutex::new(None);
/// Whether that was printed.
static TOLD: AtomicBool = AtomicBool::new(false);

/// Why init gave no answer to something, if so.
pub fn lost() -> Option<String> {
    LOST.lock().unwrap_or_else(PoisonError::into_inner).clone()
}
/// Whether nobody has printed that yet.
pub fn untold() -> bool {
    !TOLD.load(Ordering::Relaxed)
}
/// Notes that an error is printed.
pub fn tell(e: &Error) {
    if e.name() == SILENT {
        TOLD.store(true, Ordering::Relaxed);
    }
}

/// Sends one request, and gives the lines of the answer. An init that is busy or silent is an error
/// of its own.
fn exchange(request: String, wait: bool) -> bu_dbus::Result<Vec<String>> {
    if let Some(why) = lost() {
        return Err(Error::Says(SILENT.into(), why));
    }
    let why = match turn(request, wait) {
        Err(Error::Io(e))
            if [io::ErrorKind::WouldBlock, io::ErrorKind::TimedOut].contains(&e.kind()) =>
        {
            format!("init did not answer in {} seconds", TURN.as_secs())
        }
        Err(Error::Io(e)) => format!("no answer from init: {}", bu_sys::errno::reason(&e)),
        Err(Error::Says(_, why)) if why.starts_with("init is busy") => why,
        other => return other,
    };
    *LOST.lock().unwrap_or_else(PoisonError::into_inner) = Some(why.clone());
    Err(Error::Says(SILENT.into(), why))
}

fn turn(request: String, wait: bool) -> bu_dbus::Result<Vec<String>> {
    let mut stream = UnixStream::connect(SOCKET)?;
    stream.set_read_timeout((!wait).then_some(TURN))?;
    stream.set_write_timeout(Some(TURN))?;
    // Init can say that it is busy, and close, before it has the request.
    match stream.write_all((request + "\n").as_bytes()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => return Err(e.into()),
        _ => {}
    }
    answer(stream)
}

/// Asks for a thing, and gives the lines of the answer. `head` is a verb with its options.
pub fn ask<S: AsRef<str>>(head: &str, names: &[S], wait: bool) -> bu_dbus::Result<Vec<String>> {
    ask_for(head, None, names, wait)
}

/// The same with a word that is meant for all of the names.
pub fn ask_for<S: AsRef<str>>(
    head: &str,
    first: Option<&str>,
    names: &[S],
    wait: bool,
) -> bu_dbus::Result<Vec<String>> {
    let mut lines = Vec::new();
    for request in requests(head, first, names)? {
        lines.extend(exchange(request, wait)?);
    }
    Ok(lines)
}

/// Reads an answer to its end, which is `ok` or `error` with a reason.
fn answer(from: impl Read) -> bu_dbus::Result<Vec<String>> {
    let mut bytes = Vec::new();
    from.take(ANSWER).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let whole = text.strip_suffix('\n').unwrap_or_default();
    let (before, last) = whole.rsplit_once('\n').unwrap_or(("", whole));
    if last == "ok" {
        return Ok(before.lines().map(str::to_owned).collect());
    }
    let Some(why) = last.strip_prefix("error ") else {
        return Err(io::Error::other("init ended the answer before its end").into());
    };
    Err(match why.strip_prefix("permission denied") {
        Some(_) => Error::Says("AccessDenied".into(), why.into()),
        None => Error::Says("Failed".into(), why.into()),
    })
}

/// The error that a manager on the bus has for a refusal of init's: `refused UNIT CODE TEXT`.
pub fn refusal(words: &[String]) -> Option<Error> {
    let [kind, _, code, text] = words else {
        return None;
    };
    let name = match &**code {
        _ if kind != "refused" => return None,
        "not-found" | "not-loaded" => "NoSuchUnit",
        "masked" => "UnitMasked",
        "bad-setting" => "BadUnitSetting",
        "no-reload" => "JobTypeNotApplicable",
        "isolate" => "NoIsolation",
        "manual" => "OnlyByDependency",
        "destructive" => "TransactionIsDestructive",
        "cycle" => "TransactionOrderIsCyclic",
        "conflict" => "TransactionJobsConflicting",
        "no-job" => "NoSuchJob",
        "inactive" => "Inactive",
        _ => "Failed",
    };
    Some(Error::Says(name.into(), text.clone()))
}

/// The first refusal in an answer.
fn all_done(lines: &[String]) -> bu_dbus::Result<()> {
    let refused = lines.iter().find_map(|line| refusal(&words(line)));
    refused.map_or(Ok(()), Err)
}

/// What init says of each unit, in the order of the names. A name that it cannot take has the
/// reason.
pub fn show<S: AsRef<str>>(names: &[S]) -> bu_dbus::Result<Vec<bu_dbus::Result<Said>>> {
    let mut all = Vec::new();
    for request in requests("show", None, names)? {
        let lines = exchange(request, false)?;
        all.extend(lines.split(|line| line.is_empty()).map(|part| {
            match part.first().and_then(|line| refusal(&words(line))) {
                Some(refused) => Err(refused),
                None => Ok(Said::new(part)),
            }
        }));
    }
    Ok(all)
}

/// The keys that init leaves out when they have no value.
const OFTEN_EMPTY: &[&str] = &[
    "After",
    "AmbientCapabilities",
    "Asserts",
    "Before",
    "BindPaths",
    "BindReadOnlyPaths",
    "BindsTo",
    "BoundBy",
    "ConditionTimestamp",
    "Conditions",
    "ConflictedBy",
    "Conflicts",
    "ConsistsOf",
    "ActiveEnterTimestamp",
    "ActiveExitTimestamp",
    "Documentation",
    "DropInPaths",
    "Environment",
    "EnvironmentFiles",
    "ExecCondition",
    "ExecMainExitTimestamp",
    "ExecMainStartTimestamp",
    "ExecReload",
    "ExecStart",
    "ExecStartPost",
    "ExecStartPre",
    "ExecStop",
    "ExecStopPost",
    "FragmentPath",
    "Group",
    "InaccessiblePaths",
    "InactiveEnterTimestamp",
    "InactiveExitTimestamp",
    "InvocationID",
    "Job",
    "LoadError",
    "NotInForce",
    "NotShown",
    "OnFailure",
    "OnFailureOf",
    "OnSuccess",
    "OnSuccessOf",
    "PIDFile",
    "PartOf",
    "PassEnvironment",
    "Processes",
    "ReadOnlyPaths",
    "ReadWritePaths",
    "RequiredBy",
    "Requires",
    "Requisite",
    "RequisiteOf",
    "RestartForceExitStatus",
    "RestartPreventExitStatus",
    "RootDirectory",
    "SocketGroup",
    "SocketUser",
    "SourcePath",
    "StateChangeTimestamp",
    "StatusText",
    "SuccessExitStatus",
    "SupplementaryGroups",
    "Symlinks",
    "TTYPath",
    "TemporaryFileSystem",
    "TriggeredBy",
    "Triggers",
    "UnitFilePreset",
    "UnitFileState",
    "UnsetEnvironment",
    "UpheldBy",
    "Upholds",
    "User",
    "WantedBy",
    "Wants",
    "WorkingDirectory",
];

/// Properties as init writes them, one to a line. A list can have more lines than one.
#[derive(Clone, Debug, Default)]
pub struct Said(pub Vec<(String, String)>);

impl Said {
    pub fn new(lines: &[String]) -> Self {
        let pairs = lines.iter().filter_map(|line| line.split_once('='));
        Self(
            pairs
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        )
    }

    pub fn get(&self, name: &str) -> &str {
        let found = self.0.iter().find(|(known, _)| known == name);
        found.map_or("", |(_, value)| value)
    }

    /// The lines for `show`: all of them, or for each name that is asked for its own.
    pub fn lines(&self, asked: &[String], stamp: times::Stamp, all: bool) -> Vec<(String, String)> {
        let every = all || !asked.is_empty();
        let is_asked = |name: &str| asked.is_empty() || asked.iter().any(|one| one == name);
        let own = self
            .0
            .iter()
            .filter(|(key, value)| is_asked(key) && (every || !value.is_empty()));
        let own = own.map(|(key, value)| (key.clone(), restamped(value, stamp, self.exact(key))));
        let absent = OFTEN_EMPTY.iter().filter(|name| {
            every && is_asked(name) && !self.0.iter().any(|(known, _)| known == *name)
        });
        // Without a type such as that of a service it has none of its settings.
        let absent = absent.filter(|_| !self.get("Id").is_empty());
        own.chain(absent.map(|name| (name.to_string(), String::new())))
            .collect()
    }

    /// The time of a moment, which init also gives by the clock that began with the system, and
    /// there with its microseconds.
    fn exact(&self, key: &str) -> Option<u64> {
        let since: u64 = self.get(&format!("{key}Monotonic")).parse().ok()?;
        let start = times::now().checked_sub(times::monotonic())?;
        (since > 0).then_some(start + since)
    }

    /// The same with the types that the properties have on the bus.
    pub fn typed(&self) -> Properties {
        let mut all: Vec<(String, Value)> = Vec::new();
        for (key, text) in &self.0 {
            let mut value = self.value(key, text);
            // Those with a line for each part are one list.
            if key == "Listen" || key.starts_with("Exec") {
                let old = all.iter_mut().find(|(known, _)| known == key);
                if let (Some((_, Value::Array(_, old))), Value::Array(_, more)) = (old, &mut value)
                {
                    old.append(more);
                    continue;
                }
            }
            all.push((key.clone(), value));
        }
        let hidden = self.get("NotShown").split(' ').any(|key| key == "Listen");
        if hidden {
            all.push(("Listen".into(), listen("- ()")));
        }
        Properties(all)
    }

    fn value(&self, key: &str, text: &str) -> Value {
        const NUMBERS: [&str; 13] = [
            "MainPID",
            "ControlPID",
            "ExecMainPID",
            "ExecMainCode",
            "ExecMainStatus",
            "StatusErrno",
            "NRestarts",
            "NConnections",
            "NAccepted",
            "NRefused",
            "NNames",
            "NFailedUnits",
            "NJobs",
        ];
        const TEXTS: [&str; 5] = [
            "Id",
            "Description",
            "StatusText",
            "FragmentPath",
            "SourcePath",
        ];
        match key {
            _ if TEXTS.contains(&key) => text.into(),
            "LastTriggerUSecMonotonic" | "NextElapseUSecMonotonic" => {
                times::span_of(text).unwrap_or(0).into()
            }
            _ if NUMBERS.contains(&key) || key.ends_with("Monotonic") => {
                text.parse::<u64>().unwrap_or(0).into()
            }
            _ if key.ends_with("Timestamp")
                || ["NextElapseUSecRealtime", "LastTriggerUSec"].contains(&key) =>
            {
                moment(text, self.exact(key)).unwrap_or(0).into()
            }
            "Listen" => listen(text),
            _ if key.starts_with("Exec") => command(text),
            "Job" => {
                let id = text.parse::<u32>().unwrap_or(0);
                Value::Struct(vec![id.into(), job(id).as_str().into()])
            }
            "LoadError" => Value::Struct(vec!["".into(), text.into()]),
            "InvocationID" => {
                let pairs = text.as_bytes().chunks(2);
                let hex = |pair: &[u8]| {
                    let pair = std::str::from_utf8(pair).ok()?;
                    u8::from_str_radix(pair, 16).ok()
                };
                Value::Bytes(pairs.map_while(hex).collect())
            }
            _ if is_list(key) => Value::strings(text.split_whitespace()),
            _ => match text {
                "yes" => true.into(),
                "no" => false.into(),
                text => text.into(),
            },
        }
    }
}

/// The keys whose values are names or paths.
fn is_list(key: &str) -> bool {
    const LISTS: [&str; 33] = [
        "Names",
        "DropInPaths",
        "Documentation",
        "Triggers",
        "TriggeredBy",
        "Processes",
        "NotInForce",
        "NotShown",
        "Requires",
        "Requisite",
        "Wants",
        "BindsTo",
        "PartOf",
        "Upholds",
        "RequiredBy",
        "RequisiteOf",
        "WantedBy",
        "BoundBy",
        "ConsistsOf",
        "UpheldBy",
        "Conflicts",
        "ConflictedBy",
        "Before",
        "After",
        "OnFailure",
        "OnFailureOf",
        "OnSuccess",
        "OnSuccessOf",
        "PropagatesReloadTo",
        "ReloadPropagatedFrom",
        "PropagatesStopTo",
        "StopPropagatedFrom",
        "UnitPath",
    ];
    LISTS.contains(&key)
}

/// An address with its kind in brackets.
fn listen(text: &str) -> Value {
    let (address, kind) = text.rsplit_once(" (").unwrap_or((text, ""));
    let kind = kind.trim_end_matches(')');
    let pair = Value::Struct(vec![kind.into(), address.into()]);
    Value::Array("(ss)".into(), vec![pair])
}

/// `{ path=… ; argv[]=… ; … }` as the structure of the bus.
fn command(text: &str) -> Value {
    let inside = text.trim_start_matches("{ ").trim_end_matches(" }");
    let (head, tail) = inside
        .split_once(" ; ignore_errors=")
        .unwrap_or((inside, ""));
    let (path, words) = head.split_once(" ; argv[]=").unwrap_or((head, ""));
    let field = |name: &str| {
        let mut fields = tail.split(" ; ").filter_map(|part| part.split_once('='));
        fields.find(|(known, _)| *known == name).map(|(_, v)| v)
    };
    let time = |name: &str| {
        let text = field(name).unwrap_or_default();
        moment(text.trim_matches(['[', ']']), None).unwrap_or(0)
    };
    let code = field("code").and_then(|word| {
        let known = super::status::ENDS.iter().position(|end| *end == word)?;
        i32::try_from(known).ok()
    });
    let status = field("status").or(field("signal")).unwrap_or_default();
    let status = status.split('/').next().unwrap_or_default();
    let status = status.parse().ok().or_else(|| {
        let signal = bu_privilege::signal_number(std::ffi::OsStr::new(status));
        signal.filter(|&signal| signal > 0)
    });
    let one = Value::Struct(vec![
        path.trim_start_matches("path=").into(),
        Value::strings(words.split(' ')),
        tail.starts_with("yes").into(),
        time("start_time").into(),
        0u64.into(),
        time("stop_time").into(),
        0u64.into(),
        field("pid")
            .and_then(|pid| pid.parse::<u32>().ok())
            .unwrap_or(0)
            .into(),
        code.unwrap_or(0).into(),
        status.unwrap_or(0).into(),
    ]);
    Value::Array("(sasbttttuii)".into(), vec![one])
}

/// The length of a time like `Thu 2026-12-31 10:00:00 EST` at the start of a text, if it is one.
fn dated(text: &str) -> Option<usize> {
    let form = b"Aaa 0000-00-00 00:00:00 ";
    let fits = |(&b, &form): (&u8, &u8)| match form {
        b'A' => b.is_ascii_uppercase(),
        b'a' => b.is_ascii_lowercase(),
        b'0' => b.is_ascii_digit(),
        form => b == form,
    };
    let start = text.as_bytes().get(..form.len())?;
    let zone = text.as_bytes()[form.len()..].iter();
    let zone = zone.take_while(|b| b.is_ascii_alphanumeric() || b"+-:".contains(b));
    let zone = zone.count();
    (start.iter().zip(form).all(fits) && zone > 0).then_some(form.len() + zone)
}

/// The microseconds since 1970 of such a time, or of `exact` if that is the same second.
fn moment(text: &str, exact: Option<u64>) -> Option<u64> {
    dated(text).filter(|&length| length == text.len())?;
    let zone = crate::zone();
    let time = bu_service::when::parse(&text[4..23], &zone, 0)?;
    let time = u64::try_from(time).ok()?;
    // An hour comes twice when the clocks go back, and the name of the zone tells which it is.
    let same = |at: &u64| times::Stamp::Pretty.show(*at) == text;
    let hour = 3600 * times::SECOND;
    let time = [time, time + hour, time.saturating_sub(hour)]
        .into_iter()
        .find(same)
        .unwrap_or(time);
    let near = |at: &u64| at.abs_diff(time) < 2 * times::SECOND;
    Some(exact.filter(near).unwrap_or(time))
}

/// A value with its times in another form.
fn restamped(value: &str, stamp: times::Stamp, exact: Option<u64>) -> String {
    if stamp == times::Stamp::Pretty {
        return value.into();
    }
    let mut out = String::new();
    let mut rest = value;
    while let Some(c) = rest.chars().next() {
        let time = dated(rest).and_then(|length| Some((length, moment(&rest[..length], exact)?)));
        match time {
            Some((length, at)) => {
                out += &stamp.show(at);
                rest = &rest[length..];
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// The object of a job, which is only its number here.
pub fn job(id: u32) -> String {
    format!("/org/freedesktop/systemd1/job/{id}")
}

/// The units that init has. The path of a unit is its name.
pub fn units() -> bu_dbus::Result<Vec<Row>> {
    let lines = ask::<&str>("list-units", &[], false)?;
    let waits = |line: &String| words(line).get(4).is_some_and(|job| !job.is_empty());
    let jobs = match lines.iter().any(waits) {
        true => ask::<&str>("list-jobs", &[], false)?,
        false => Vec::new(),
    };
    let jobs: Vec<_> = jobs.iter().map(|line| words(line)).collect();
    let row = |line: &String| {
        let [name, load, active, sub, job_type, description] = words(line).try_into().ok()?;
        let job = jobs.iter().find(|job| job.get(1) == Some(&name));
        Some(Row {
            job: job.and_then(|job| job[0].parse().ok()).unwrap_or(0),
            path: name.clone(),
            following: String::new(),
            name,
            description,
            load,
            active,
            sub,
            job_type,
        })
    };
    Ok(lines.iter().filter_map(row).collect())
}

/// Rows of an answer as the bus has lists of structures, with a number where `numbers` says so.
fn rows(lines: &[String], numbers: &[usize]) -> Vec<Value> {
    let cell = |(n, word): (usize, String)| match numbers.contains(&n) {
        true => word.parse::<u64>().unwrap_or(0).into(),
        false => word.as_str().into(),
    };
    let row =
        |line: &String| Value::Struct(words(line).into_iter().enumerate().map(cell).collect());
    vec![Value::Array("(ss)".into(), lines.iter().map(row).collect())]
}

/// The command of a process, or its name in brackets.
pub fn command_of(pid: u32) -> String {
    let proc = bu_proc::Proc::new("/");
    let words = proc.cmdline(pid).unwrap_or_default();
    if !words.is_empty() {
        return String::from_utf8_lossy(&words.join(&b' ')).into_owned();
    }
    let stat = proc.stat(pid).ok();
    stat.map_or(String::new(), |stat| {
        format!("[{}]", String::from_utf8_lossy(&stat.comm))
    })
}

/// The processes of a unit, as the bus has them: no group, the number, and the command.
fn processes(name: &str) -> bu_dbus::Result<Vec<Value>> {
    let said = of(name)?;
    let row = |pid: u32| Value::Struct(vec!["".into(), pid.into(), (*command_of(pid)).into()]);
    let pids = said.get("Processes").split_whitespace();
    let rows = pids.filter_map(|pid| pid.parse().ok()).map(row).collect();
    Ok(vec![Value::Array("(sus)".into(), rows)])
}

/// The unit whose process this is.
fn of_process(pid: &str) -> bu_dbus::Result<String> {
    let names: Vec<_> = units()?.into_iter().map(|row| row.name).collect();
    for said in show(&names)?.into_iter().flatten() {
        if said
            .get("Processes")
            .split_whitespace()
            .any(|own| own == pid)
        {
            return Ok(said.get("Id").into());
        }
    }
    Err(Error::Says(
        "NoSuchUnit".into(),
        format!("PID {pid} does not belong to any loaded unit."),
    ))
}

/// A method of org.freedesktop.systemd1(5) that init has a request for.
pub fn call(member: &str, body: &[Value]) -> bu_dbus::Result<Vec<Value>> {
    let text = |n: usize| body.get(n).and_then(Value::text).unwrap_or_default();
    let number = |n: usize| {
        let value = body.get(n);
        let value = value.and_then(|v| v.signed().or(v.number().map(|n| n as i64)));
        value.unwrap_or(0).to_string()
    };
    let path = |path: String| vec![Value::Path(path)];
    match member {
        // What is there is asked for with its properties.
        "LoadUnit" => Ok(path(text(0).into())),
        "GetUnitByPID" => of_process(&number(0)).map(path),
        "GetUnitProcesses" => processes(text(0)),
        "GetDefaultTarget" => {
            let own = Said::new(&ask::<&str>("show", &[], false)?);
            Ok(vec![own.get("DefaultUnit").into()])
        }
        "ListJobs" => Ok(rows(&ask::<&str>("list-jobs", &[], false)?, &[0])),
        // Init does not tell which jobs wait for which.
        "GetJobBefore" | "GetJobAfter" => Ok(rows(&[], &[])),
        "ListUnitFilesByPatterns" => Ok(rows(&ask::<&str>("list-unit-files", &[], false)?, &[])),
        "GetUnitFileState" => Ok(vec![(*enabled(text(0))?).into()]),
        "GetUnitFileLinks" => {
            let how = bu_unit::How {
                runtime: body.get(1).and_then(Value::truth) == Some(true),
                force: false,
            };
            let units = bu_unit::Units::new(None, bu_unit::Scope::System).ok();
            let name = bu_unit::Name::new(text(0));
            let links = units
                .zip(name)
                .map(|(units, name)| units.links_to(&name, how));
            let links = links.unwrap_or_default();
            let links = links.iter().filter_map(|link| link.to_str());
            Ok(vec![Value::strings(links)])
        }
        "Reload" => ask::<&str>("daemon-reload", &[], true).map(|_| vec![]),
        "ResetFailed" => ask::<&str>("reset-failed", &[], false).map(|_| vec![]),
        "ClearJobs" => ask::<&str>("cancel", &[], false).map(|_| vec![]),
        "ResetFailedUnit" => {
            all_done(&ask("reset-failed", &[text(0)], false)?)?;
            Ok(vec![])
        }
        "CancelJob" => {
            all_done(&ask("cancel", &[number(0)], false)?)?;
            Ok(vec![])
        }
        "KillUnit" => {
            let head = format!("kill whom={} signal={}", text(1), number(2));
            all_done(&ask(&head, &[text(0)], false)?)?;
            Ok(vec![])
        }
        _ => Err(Error::Says(
            "UnknownMethod".into(),
            "Breenix's init has no request for this".into(),
        )),
    }
}

/// Whether the state of a unit file, as init and its files tell it.
fn enabled(name: &str) -> bu_dbus::Result<String> {
    let missing = || {
        Error::Says(
            "NoSuchUnitFile".into(),
            format!("Unit {name} does not exist"),
        )
    };
    let unit = bu_unit::Name::new(name).ok_or_else(missing)?;
    // A template has a file, and init knows only units that are made from one.
    let own = match unit.is_template() {
        true => Said::default(),
        false => of(name)?,
    };
    if own.get("TableState").is_empty() {
        let units = bu_unit::Units::new(None, bu_unit::Scope::System);
        let state = units.and_then(|units| units.state(&unit));
        match state {
            Ok(bu_unit::State::NotFound) | Err(bu_unit::Problem::Missing(_)) => {}
            Ok(state) => return Ok(state.name().into()),
            Err(e) => return Err(Error::Says("Failed".into(), e.to_string())),
        }
    }
    match own.get("UnitFileState") {
        "" => Err(missing()),
        // A link to one of init's own targets, which have no file. Another name of a service of the
        // table is no link, and has the state of the service.
        _ if own.get("TableState").is_empty()
            && own.get("Id") != name
            && !own.get("Id").is_empty() =>
        {
            Ok("alias".into())
        }
        state => Ok(state.into()),
    }
}

/// Whether a unit is a service of init's table.
pub fn table(name: &str) -> bool {
    of(name).is_ok_and(|said| !said.get("TableState").is_empty())
}

/// The properties of init itself.
pub fn own() -> bu_dbus::Result<Said> {
    Ok(Said::new(&ask::<&str>("show", &[], false)?))
}

/// The properties of one unit, or of a job by its object. For a service of init's table they have
/// what the table says too.
pub fn of(path: &str) -> bu_dbus::Result<Said> {
    if let Some(id) = path.strip_prefix("/org/freedesktop/systemd1/job/") {
        let jobs = ask::<&str>("list-jobs", &[], false)?;
        let jobs = jobs.iter().map(|line| words(line));
        let job = jobs
            .into_iter()
            .find(|job| job.first().is_some_and(|n| n == id));
        let Some(job) = job.filter(|job| job.len() == 4) else {
            return Err(Error::Says(
                "NoSuchJob".into(),
                format!("Job {id} does not exist."),
            ));
        };
        let keys = ["Id", "Unit", "JobType", "State"].map(str::to_owned);
        return Ok(Said(keys.into_iter().zip(job).collect()));
    }
    let said = all(&[path])?.into_iter().next();
    said.unwrap_or_else(|| Ok(Said::default()))
}

/// The properties of units, in the order of their names.
pub fn all<S: AsRef<str>>(names: &[S]) -> bu_dbus::Result<Vec<bu_dbus::Result<Said>>> {
    let mut found = show(names)?;
    let mut system = None;
    for said in found.iter_mut().flatten() {
        if said.get("TableState").is_empty() {
            continue;
        }
        let system = system
            .get_or_insert_with(|| bu_service::System::read(Path::new("/")).unwrap_or_default());
        let id = said.get("Id");
        let more = crate::show::table(system, id.strip_suffix(".service").unwrap_or(id));
        for (key, value) in more {
            if !said.0.iter().any(|(known, _)| known == key) {
                said.0.push((key.into(), value));
            }
        }
    }
    Ok(found)
}

#[test]
fn words_come_back_as_they_were_sent() {
    for word in ["a", "", "a b", "say \"hi\"", "back\\slash", "a;b", "it's"] {
        let sent = quoted(word).unwrap();
        assert_eq!(words(&format!("x {sent}  y")), ["x", word, "y"], "{sent}");
    }
    assert_eq!(quoted("a\nb"), None);
    assert_eq!(words("a \"open"), ["a", "open"]);
    assert_eq!(words("a \"x\\"), ["a", "x"]);
}

#[test]
fn a_request_is_never_longer_than_a_line() {
    let names: Vec<String> = (0..500).map(|n| format!("unit-{n}.service")).collect();
    let sent = requests("show", None, &names).unwrap();
    assert!(sent.len() > 1 && sent.iter().all(|line| line.len() < LINE));
    let told: usize = sent.iter().map(|line| words(line).len() - 2).sum();
    assert_eq!(told, names.len());
    assert!(requests("show", None, &["x".repeat(LINE)]).is_err());
    // Each part names what all of them are for.
    let sent = requests("add-wants", Some("a.target"), &names).unwrap();
    assert!(sent.len() > 1 && sent.iter().all(|line| line.len() < LINE));
    let first = |line: &String| words(line)[2] == "a.target";
    assert!(sent.iter().all(first));
    let told: usize = sent.iter().map(|line| words(line).len() - 3).sum();
    assert_eq!(told, names.len());
    let sent = requests::<&str>("set-default", Some("a.target"), &[]).unwrap();
    assert_eq!(sent, ["set-default -- a.target"]);
}

#[test]
fn an_answer_has_an_end() {
    let read = |text: &str| answer(text.as_bytes());
    assert_eq!(read("a b\nok\n").unwrap(), ["a b"]);
    assert_eq!(read("ok\n").unwrap(), [""; 0]);
    let e = read("error permission denied: only root\n").unwrap_err();
    assert_eq!(
        (e.name(), &*e.to_string()),
        ("AccessDenied", "Access denied")
    );
    assert_eq!(read("a\nerror no\n").unwrap_err().to_string(), "no");
    for part in ["", "ok", "a b\n", "a b\no"] {
        assert!(matches!(read(part), Err(Error::Io(_))), "{part}");
    }
}

#[test]
fn properties_have_the_types_of_the_bus() {
    let lines = [
        "Id=a.service",
        "MainPID=12",
        "NeedDaemonReload=no",
        "Triggers=b.service c.service",
        "Listen=/run/a b (Stream)",
        "Listen=[::]:80 (Stream)",
        "ExecStart={ path=/bin/x ; argv[]=/bin/x -y ; ignore_errors=yes ; start_time=[n/a] ; stop_time=[n/a] ; pid=7 ; code=killed ; status=9/KILL }",
        "ActiveEnterTimestamp=Thu 2026-12-31 10:00:00 UTC",
        "StatusText=no",
    ];
    let said = Said::new(&lines.map(str::to_owned));
    let own = said.typed();
    assert_eq!(own.number("MainPID"), Some(12));
    assert!(!own.is("NeedDaemonReload"));
    assert_eq!(own.words("Triggers"), ["b.service", "c.service"]);
    let listens: Vec<_> = own.items("Listen").iter().map(Value::words).collect();
    assert_eq!(listens, [["Stream", "/run/a b"], ["Stream", "[::]:80"]]);
    let run = own.items("ExecStart")[0].items();
    assert_eq!(run[1].words(), ["/bin/x", "-y"]);
    assert_eq!(run[2].truth(), Some(true));
    assert_eq!(
        (run[7].number(), run[8].signed(), run[9].signed()),
        (Some(7), Some(2), Some(9))
    );
    assert_eq!(own.text("StatusText"), "no");
    let all = said.lines(
        &["User".into(), "MainPID".into()],
        times::Stamp::Pretty,
        false,
    );
    assert_eq!(
        all,
        [
            ("MainPID".into(), "12".into()),
            ("User".into(), String::new())
        ]
    );
}

#[test]
fn a_damaged_answer_is_no_panic() {
    let good = "Listen=/run/a (Stream)\nExecStart={ path=/a ; argv[]=/a ; ignore_errors=no ; pid=1 ; code=exited ; status=1/FAILURE }\nNextElapseUSecRealtime=Thu 2026-12-31 10:00:00 EST\nInvocationID=00ff\nrefused \"a\\\" b\" x \"y\"";
    let mut seed = 7u64;
    for _ in 0..4000 {
        let mut bytes = good.as_bytes().to_vec();
        for _ in 0..3 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let at = (seed >> 33) as usize % bytes.len();
            if seed >> 60 < 8 {
                bytes[at] = (seed >> 40) as u8;
            } else {
                bytes.truncate(at.max(1));
            }
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        lines.iter().for_each(|line| drop(words(line)));
        Said::new(&lines).typed();
        Said::new(&lines).lines(&[], times::Stamp::Unix, true);
    }
}
