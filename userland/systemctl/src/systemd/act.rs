//! Jobs: starting, stopping, restarting, and reloading units, and waiting for them.
use super::{fail, init, manager::Manager, Did, Options};
use crate::safe;
use bu_dbus::{Error, Value};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// The method of a verb, the type of its job, and whether it stops a unit.
struct Verb {
    /// The word for messages.
    name: &'static str,
    method: &'static str,
    job: &'static str,
}

fn verb(word: &str) -> Verb {
    let (name, method, job) = match word {
        "start" => ("start", "StartUnit", "start"),
        "stop" | "condstop" => ("stop", "StopUnit", "stop"),
        "reload" => ("reload", "ReloadUnit", "reload"),
        "restart" => ("restart", "RestartUnit", "restart"),
        "try-restart" | "condrestart" => ("try-restart", "TryRestartUnit", "try-restart"),
        "reload-or-restart" => (
            "reload-or-restart",
            "ReloadOrRestartUnit",
            "reload-or-restart",
        ),
        _ => (
            "reload-or-try-restart",
            "ReloadOrTryRestartUnit",
            "reload-or-try-restart",
        ),
    };
    Verb { name, method, job }
}

const LOST: &str = "Failed to wait for response";

/// Jobs that are not done yet.
#[derive(Default)]
pub struct Jobs {
    /// The names of their units, by the objects of the jobs.
    units: HashMap<String, String>,
    /// They stop units.
    stop: bool,
}

impl Jobs {
    pub fn add(&mut self, path: String, unit: String) {
        self.units.insert(path, unit);
    }

    /// How a job ended that a manager which started anew no longer has: what its unit came to.
    fn result(&self, manager: &mut Manager, unit: &str) -> &'static str {
        match manager.active(unit).as_deref() {
            Ok("failed") if !self.stop => "failed",
            _ => "done",
        }
    }
}

pub fn act(o: &Options, word: &str, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    if o.marked {
        if word != "reload-or-restart" {
            return fail("--marked may only be used with 'reload-or-restart'.");
        }
        return marked(o, &mut manager);
    }
    if words.is_empty() {
        return fail("List of units to restart/reload is required.");
    }
    let isolate = word == "isolate";
    let kind = if isolate { "target" } else { "service" };
    if word == "start"
        && !o.no_warn
        && !o.quiet
        && !o.all
        && words.iter().any(|w| super::is_glob(w))
    {
        bu_sys::eprintln!("Warning: systemctl start called with a glob pattern.\nHint: a pattern finds only units that are loaded, and most of those run already.\n      --all also takes the inactive ones that other units refer to.");
    }
    let names = manager.names(o, words, kind)?;
    let verb = verb(if isolate { "start" } else { word });
    let mode = o.mode.as_deref();
    let mode = mode.unwrap_or(if isolate { "isolate" } else { "replace" });
    run(o, &mut manager, &verb, &names, mode)
}

/// Starts, stops, or tries to restart units after a change of their files, as --now has it.
pub fn now(o: &Options, manager: &mut Manager, word: &str, names: &[String]) -> Did<u8> {
    run(
        o,
        manager,
        &verb(word),
        names,
        o.mode.as_deref().unwrap_or("replace"),
    )
}

/// Starts one unit in a mode of its own, as `rescue` and `reboot` do.
pub fn enter(o: &Options, manager: &mut Manager, unit: &str, mode: &str, wait: bool) -> Did<u8> {
    let o = Options {
        no_block: o.no_block || !wait,
        // Until its job is done, and not until the target stops again.
        wait: false,
        ..o.clone()
    };
    run(&o, manager, &verb("start"), &[unit.to_owned()], mode)
}

fn run(o: &Options, manager: &mut Manager, verb: &Verb, names: &[String], mode: &str) -> Did<u8> {
    if o.dry_run {
        return Ok(0);
    }
    if manager.is_init() {
        return requested(o, manager, verb, names, mode);
    }
    manager.ask(o);
    let block = !o.no_block;
    if block {
        if let Err(e) = subscribe(manager, o.wait) {
            return fail(format!("Failed to subscribe: {}", safe(&e.to_string())));
        }
    }
    let mut status = 0;
    let mut jobs = Jobs {
        stop: verb.job == "stop",
        ..Jobs::default()
    };
    let mut started = Vec::new();
    for name in names {
        if verb.job != "stop" {
            manager.warn_changed(o, name);
        }
        let queued = if o.transaction {
            transaction(o, manager, verb, name, mode)
        } else {
            manager.word(verb.method, vec![(**name).into(), mode.into()])
        };
        let queued = queued.and_then(|job| match job.is_empty() {
            true => Err(Error::Wrong(bu_dbus::Wrong("a job without a name"))),
            false => Ok(job),
        });
        match queued {
            Ok(job) => {
                jobs.add(job, name.clone());
                started.push(name.clone());
            }
            Err(e) => {
                let code = refused(o, verb.name, name, &e);
                status = if status == 0 { code } else { status };
            }
        }
    }
    if block {
        started.retain(|_| o.wait);
        let code = wait(o, manager, jobs, &started)?;
        status = if status == 0 { code } else { status };
    }
    if verb.job == "stop" {
        for name in names {
            manager.warn_triggers(o, name, "Stopping");
        }
    }
    Ok(status)
}

/// The same by Breenix's init, which answers when the jobs are done.
fn requested(
    o: &Options,
    manager: &mut Manager,
    verb: &Verb,
    names: &[String],
    mode: &str,
) -> Did<u8> {
    let word = match verb.job {
        "reload-or-try-restart" => "try-reload-or-restart",
        word => word,
    };
    // Init lets nothing start any more once the system ends.
    let mode = mode.trim_end_matches("-irreversibly");
    let wait = if o.no_block { " wait=no" } else { "" };
    if verb.job != "stop" && !o.no_warn && !o.quiet {
        let found = init::show(names).unwrap_or_default();
        for (name, said) in names.iter().zip(found) {
            if said.is_ok_and(|said| said.get("NeedDaemonReload") == "yes") {
                super::manager::changed_on_disk(o, name);
            }
        }
    }
    let mut status = 0;
    let mut worse = |code: u8| status = if status == 0 { code } else { status };
    let mut started = Vec::new();
    let head = format!("{word} mode={mode}{wait}");
    // Init refuses whoever may not do it before it looks for the unit.
    let unknown = |name: &str, e: &Error| {
        let there = || {
            let found = init::show(&[name.to_owned()]).unwrap_or_default();
            let mut found = found.into_iter().flatten();
            found.all(|said| said.get("LoadState") != "not-found")
        };
        if e.name() != "AccessDenied" || there() {
            return None;
        }
        let what = if verb.job == "stop" {
            "loaded"
        } else {
            "found"
        };
        let text = format!("Unit {name} not {what}.");
        Some(Error::Says("NoSuchUnit".into(), text))
    };
    match init::ask(&head, names, !o.no_block) {
        Ok(lines) => {
            for line in lines {
                let words = init::words(&line);
                if let Some(e) = init::refusal(&words) {
                    let e = unknown(&words[1], &e).unwrap_or(e);
                    worse(refused(o, verb.name, &words[1], &e));
                } else if let [_, unit, _, result, _] = &words[..] {
                    if ended(o, manager, unit, result) {
                        started.push(unit.clone());
                    } else {
                        worse(1);
                    }
                }
            }
        }
        Err(e) => {
            for name in names {
                let other = unknown(name, &e);
                worse(refused(o, verb.name, name, other.as_ref().unwrap_or(&e)));
            }
        }
    }
    if o.wait {
        worse(over(manager, started)?);
    }
    if verb.job == "stop" {
        for name in names {
            manager.warn_triggers(o, name, "Stopping");
        }
    }
    Ok(status)
}

/// Waits until units that init started have ended.
fn over(manager: &mut Manager, mut units: Vec<String>) -> Did<u8> {
    let mut status = 0;
    let mut pause = Duration::from_millis(50);
    loop {
        let mut left = Vec::new();
        for unit in units {
            match manager.active(&unit).as_deref() {
                Ok("failed") => status = 1,
                Ok("inactive") => {}
                Ok(_) => left.push(unit),
                Err(e) => return super::manager::refused(LOST, e),
            }
        }
        if left.is_empty() {
            return Ok(status);
        }
        units = left;
        std::thread::sleep(pause);
        pause = (pause * 5 / 4).min(Duration::from_secs(1));
    }
}

/// Asks for the signals about jobs, and with `states` for those about units.
fn subscribe(manager: &mut Manager, states: bool) -> bu_dbus::Result<()> {
    manager.listen(states)?;
    manager.call("Subscribe", vec![]).map(|_| ())
}

/// The same request, with the jobs that it brings along told.
fn transaction(
    o: &Options,
    manager: &mut Manager,
    verb: &Verb,
    name: &str,
    mode: &str,
) -> bu_dbus::Result<String> {
    let body = vec![name.into(), verb.job.into(), mode.into()];
    let found = manager.call("EnqueueUnitJob", body)?;
    let text = |value: Option<&Value>| safe(value.and_then(Value::text).unwrap_or_default());
    let number = |value: Option<&Value>| value.and_then(Value::number).unwrap_or(0);
    let path = found.get(1).and_then(Value::text).unwrap_or_default();
    if !o.quiet {
        bu_sys::eprintln!(
            "Enqueued anchor job {} {}/{}.",
            number(found.first()),
            text(found.get(2)),
            text(found.get(4))
        );
        for job in found.get(5).map(Value::items).unwrap_or_default() {
            let job = job.items();
            bu_sys::eprintln!(
                "Enqueued auxiliary job {} {}/{}.",
                number(job.first()),
                text(job.get(2)),
                text(job.get(4))
            );
        }
    }
    Ok(path.to_owned())
}

/// Tells why no job was made, and gives the status for it.
fn refused(o: &Options, verb: &str, name: &str, e: &Error) -> u8 {
    let name = safe(name);
    // Init says by itself what is no failure of a job.
    if e.name() == "Inactive" {
        bu_sys::eprintln!("{}", safe(&e.to_string()));
        return 1;
    }
    init::tell(e);
    bu_sys::eprintln!("Failed to {verb} {name}: {}", safe(&e.to_string()));
    // What says all by itself needs no hint.
    let plain = ["NoSuchUnit", "UnitMasked", "JobTypeNotApplicable"].contains(&e.name());
    if !plain && !o.quiet {
        let user = if o.user() { " --user" } else { "" };
        bu_sys::eprintln!(
            "See {} logs and 'systemctl{user} status {name}' for details.",
            if o.user() { "user" } else { "system" }
        );
    }
    match e.name() {
        "NoSuchUnit" => 5,
        "JobTypeNotApplicable" => 3,
        "NoIsolation" | "OnlyByDependency" | "TransactionIsDestructive" => 4,
        _ => 1,
    }
}

fn marked(o: &Options, manager: &mut Manager) -> Did<u8> {
    manager.ask(o);
    let block = !o.no_block;
    if block {
        if let Err(e) = subscribe(manager, false) {
            return fail(format!("Failed to subscribe: {}", safe(&e.to_string())));
        }
    }
    let found = match manager.call("EnqueueMarkedJobs", vec![]) {
        Ok(found) => found,
        Err(e) => return super::manager::refused("Failed to start jobs", &e),
    };
    let mut jobs = Jobs::default();
    for path in found.first().map(Value::words).unwrap_or_default() {
        jobs.add(path.into(), String::new());
    }
    if block {
        wait(o, manager, jobs, &[])
    } else {
        Ok(0)
    }
}

/// Waits until the jobs are done, and until the units in `started` have ended again. A job can
/// take as long as it takes.
pub fn wait(o: &Options, manager: &mut Manager, mut jobs: Jobs, started: &[String]) -> Did<u8> {
    let lost = |e: &Error| super::manager::refused::<bool>(LOST, e);
    let mut status = 0;
    let mut running: HashMap<String, String> = HashMap::new();
    for name in started {
        if let Ok(path) = manager.unit(name) {
            running.insert(path, name.clone());
        }
    }
    let mut look: HashSet<String> = HashSet::new();
    // Jobs that a manager which started anew does not know. It can have told of their end by then.
    let mut gone: Vec<String> = Vec::new();
    while !jobs.units.is_empty() || !running.is_empty() {
        // A unit counts as ended only when no job for it is left.
        for path in look.drain() {
            let Some(name) = running.get(&path) else {
                continue;
            };
            if jobs.units.values().any(|unit| unit == name) {
                continue;
            }
            let state = match manager.get(&path, "ActiveState") {
                // The manager itself is away. When it is back, all units are looked at.
                Err(e) if ["NoReply", "ServiceUnknown"].contains(&e.name()) => continue,
                state => state.ok(),
            };
            let state = state.and_then(|v| v.text().map(str::to_owned));
            match state.as_deref() {
                Some("failed") => status = 1,
                Some("inactive") | None => {}
                _ => continue,
            }
            running.remove(&path);
        }
        if jobs.units.is_empty() && running.is_empty() {
            break;
        }
        let now = (!gone.is_empty()).then(Instant::now);
        let signal = match manager.bus().and_then(|bus| bus.signal(now)) {
            // With daemon-reexec it comes back, and has its jobs still.
            Ok(Some(signal)) if bu_dbus::lost(&signal) => {
                if !manager.back().or_else(|e| lost(&e))? {
                    return fail(format!("{LOST}: The service manager has gone"));
                }
                gone.clear();
                for path in jobs.units.keys() {
                    if !manager.has_job(path).or_else(|e| lost(&e))? {
                        gone.push(path.clone());
                    }
                }
                look.extend(running.keys().cloned());
                continue;
            }
            Ok(Some(signal)) => signal,
            Ok(None) => {
                for path in gone.drain(..) {
                    let Some(unit) = jobs.units.remove(&path) else {
                        continue;
                    };
                    let result = jobs.result(manager, &unit);
                    if !ended(o, manager, &unit, result) {
                        status = 1;
                    }
                }
                look.extend(running.keys().cloned());
                continue;
            }
            Err(e) => return super::manager::refused(LOST, &e),
        };
        let path = signal.path.as_deref().unwrap_or_default();
        if running.contains_key(path) {
            look.insert(path.to_owned());
        }
        if signal.member.as_deref() != Some("JobRemoved") {
            continue;
        }
        let text = |n: usize| signal.body.get(n).and_then(Value::text).unwrap_or_default();
        let Some(own) = jobs.units.remove(text(1)) else {
            continue;
        };
        let unit = if text(2).is_empty() { &*own } else { text(2) };
        if !ended(o, manager, unit, text(3)) {
            status = 1;
        }
        look.extend(running.keys().cloned());
    }
    Ok(status)
}

/// Tells how a job ended. False if it did not do its work.
fn ended(o: &Options, manager: &mut Manager, unit: &str, result: &str) -> bool {
    let name = safe(unit);
    let good = ["done", "skipped"].contains(&result);
    if o.quiet {
        return good;
    }
    match result {
        "done" | "skipped" => {
            if o.transaction {
                bu_sys::eprintln!("Job for {name} finished.");
            }
        }
        "canceled" => bu_sys::eprintln!("Job for {name} canceled."),
        "timeout" => bu_sys::eprintln!("Job for {name} timed out."),
        "dependency" => bu_sys::eprintln!(
            "A dependency job for {name} failed. See 'journalctl -xe' for details."
        ),
        "invalid" => bu_sys::eprintln!("{name} is not active, cannot reload."),
        "assert" => bu_sys::eprintln!("Assertion failed on job for {name}."),
        "unsupported" => {
            bu_sys::eprintln!("Operation on or unit type of {name} not supported on this system.")
        }
        "once" => bu_sys::eprintln!("{name} may run only once, and has done so."),
        _ => failed(o, manager, unit),
    }
    good
}

fn failed(o: &Options, manager: &mut Manager, unit: &str) {
    let name = safe(unit);
    let result = manager.unit_properties(unit).unwrap_or_default();
    let result = if unit.ends_with(".service") {
        result.text("Result").to_owned()
    } else {
        String::new()
    };
    let reason = match &*result {
        "resources" => "of unavailable resources or another system error",
        "protocol" => "the service did not take the steps required by its unit configuration",
        "timeout" => "a timeout was exceeded",
        "exit-code" => "the control process exited with error code",
        "signal" | "core-dump" => "a fatal signal was delivered to the control process",
        "watchdog" => "the service did not tell its watchdog in time that it lives",
        "start-limit-hit" => "it was started too often in a short time",
        "oom-kill" => "a process of it was killed for want of memory",
        _ => "",
    };
    let gap = if reason.is_empty() { "" } else { " because " };
    bu_sys::eprintln!("Job for {name} failed{gap}{reason}.");
    let (user, log) = if o.user() {
        (" --user", "--user -xeu")
    } else {
        ("", "-xeu")
    };
    bu_sys::eprintln!(
        "See \"systemctl{user} status {name}\" and \"journalctl {log} {name}\" for details."
    );
    if result == "start-limit-hit" {
        bu_sys::eprintln!("'systemctl{user} reset-failed {name}' lets it start again at once.");
    }
}
