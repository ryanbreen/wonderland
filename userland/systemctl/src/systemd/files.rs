//! Unit files: enabling, masking, linking, and listing them, over the bus or below --root alone.
use super::{
    absolute, act, arrow, fail, init, is_glob, lists,
    manager::{refused, Manager},
    matches, other, page,
    status::Paint,
    Did, Options,
};
use crate::{list::table, safe};
use bu_dbus::{Properties, Value};
use bu_json::Json;
use bu_service::{Service, System};
use bu_unit::{Change, How, Name, Outcome, Problem, Scope, State, Units};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// What takes over units that have a script of their own in /etc/init.d.
const SYSV: &str = "/usr/lib/systemd/systemd-sysv-install";

/// The targets that Breenix's init has itself, without a file.
const TARGETS: [&str; 35] = [
    "sysinit",
    "basic",
    "multi-user",
    "graphical",
    "rescue",
    "emergency",
    "network-pre",
    "network",
    "network-online",
    "nss-lookup",
    "nss-user-lookup",
    "local-fs-pre",
    "local-fs",
    "remote-fs-pre",
    "remote-fs",
    "sockets",
    "timers",
    "paths",
    "slices",
    "swap",
    "time-set",
    "time-sync",
    "getty",
    "getty-pre",
    "cryptsetup",
    "integritysetup",
    "printer",
    "sound",
    "shutdown",
    "umount",
    "final",
    "reboot",
    "poweroff",
    "halt",
    "exit",
];

/// Other names that init has for some of them.
const OTHERS: [&str; 9] = [
    "default",
    "runlevel0",
    "runlevel1",
    "runlevel2",
    "runlevel3",
    "runlevel4",
    "runlevel5",
    "runlevel6",
    "ctrl-alt-del",
];
/// The one that it starts when nobody has set another.
const DEFAULT: &str = "graphical.target";

/// Whether the files are those of a Breenix below --root.
fn is_breenix(o: &Options) -> bool {
    o.root().is_some_and(System::is_below)
}

/// The services in the table of the Breenix below --root, whose init has them and no file of the
/// same name. Another system has none.
fn in_table(o: &Options) -> Did<System> {
    let Some(root) = o.root().filter(|root| System::is_below(root)) else {
        return Ok(System::default());
    };
    System::read(root).or_else(|e| {
        fail(format!(
            "Failed to read the table of services: {}",
            safe(&bu_sys::errno::reason(&e))
        ))
    })
}

/// The service of the table that a name stands for, in the order of init: a name in the table, then
/// a unit file, and then another name of a service in the table.
fn own<'a>(table: &'a System, units: &Units, name: &str) -> Option<&'a Service> {
    let exact = table.exact(name.strip_suffix(".service").unwrap_or(name));
    let has_file = || Name::new(name).is_some_and(|name| units.has(&name).unwrap_or(true));
    exact.or_else(|| table.find(name).filter(|_| !has_file()))
}

/// The state of a service in the table, which can be masked as any other unit.
fn state(units: &Units, service: &Service) -> &'static str {
    let file = Name::new(&service.unit()).and_then(|name| units.state(&name).ok());
    match file {
        Some(state @ (State::Masked | State::MaskedRuntime)) => state.name(),
        _ => service.enablement(),
    }
}

fn units(o: &Options, what: &str) -> Did<Units> {
    // The files of a user are in no other system than this.
    let units = match (o.root(), o.place.scope) {
        (Some(_), Scope::User) => Err(Problem::Argument),
        (Some(root), scope) if System::is_below(root) => Units::new(Some(root), scope)
            .map(|units| units.also(TARGETS.map(|name| format!("{name}.target")))),
        (root, scope) => Units::new(root, scope),
    };
    units.or_else(|e| {
        let why = shown(&e);
        // Only what was to change something ends with a dot.
        let end = if what.starts_with("get ") { "" } else { "." };
        fail(format!(
            "Failed to {what}: {}{end}",
            why.trim_end_matches('.')
        ))
    })
}

fn shown(problem: &Problem) -> String {
    safe(&problem.to_string())
}

/// Prints what there is to say about files that were read.
fn notes(units: &Units) {
    for note in units.notes() {
        bu_sys::eprintln!("{}", safe(&note));
    }
}

pub fn run(o: &Options, verb: &str, words: &[&str]) -> Did<u8> {
    match verb {
        "list-unit-files" => list(o, words),
        "is-enabled" => are_enabled(o, words),
        "get-default" => default(o),
        "is-system-running" => lists::running(o),
        _ => change(o, verb, words),
    }
}

/// The names of units that words mean, or paths for the verbs that take a file.
fn meant(o: &Options, verb: &str, words: &[&str], kind: &str) -> Did<Vec<String>> {
    let mut names = Vec::new();
    for word in words {
        if kind == "target" && word.is_empty() {
            return fail("Failed to mangle unit name: Invalid argument");
        }
        if word.contains('/') && kind != "target" {
            let path = absolute(word);
            if verb == "disable" {
                bu_sys::eprintln!("Warning: Can't execute disable on the unit file path. Proceeding with the unit name.");
                names.push(last(&path.to_string_lossy()).to_owned());
            } else {
                names.push(path.to_string_lossy().into_owned());
            }
            continue;
        }
        if is_glob(word) && !o.quiet {
            let as_what = if verb.starts_with("add-") && kind == "target" {
                "as target".to_owned()
            } else if verb == "is-enabled" {
                "to check".to_owned()
            } else {
                format!("to {verb}")
            };
            bu_sys::eprintln!(
                "Glob pattern passed {as_what}, but globs are not supported for this."
            );
        }
        let name = super::meant(o, word, kind);
        if Name::new(&name).is_none() {
            return fail(format!(
                "Failed to mangle unit name or path '{}': Invalid argument",
                safe(word)
            ));
        }
        names.push(name);
    }
    Ok(names)
}

/// The name in a path.
fn last(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Hands services with a script in /etc/init.d to the tool of the distribution for them, as
/// systemd's command does. The names that are left have unit files. For `is-enabled` the answers
/// of the others come with them.
fn old_scripts(o: &Options, verb: &str, names: Vec<String>) -> Did<(Vec<String>, Vec<bool>)> {
    let skipped = std::env::var("SYSTEMCTL_SKIP_SYSV").is_ok_and(|v| v == "1");
    let known = ["enable", "disable", "is-enabled"].contains(&verb);
    let elsewhere = o.place.scope != Scope::System || o.host().is_some() || o.breenix();
    if skipped || !known || elsewhere {
        return Ok((names, Vec::new()));
    }
    rooted(o)?;
    let units = units(o, "look up unit files")?;
    let mut left = Vec::new();
    let mut answers = Vec::new();
    for word in names {
        let name = Name::new(&word).filter(|name| name.kind() == "service");
        let Some(name) = name else {
            left.push(word);
            continue;
        };
        let native = match units.has(&name) {
            Ok(native) => native,
            Err(e) => return fail(format!("Failed to look up unit file state: {}", shown(&e))),
        };
        let root = o.root().unwrap_or(Path::new("/"));
        let script = root.join("etc/init.d").join(name.stem());
        if !script.exists() || (native && verb == "is-enabled") {
            left.push(word);
            continue;
        }
        let mut tool = Command::new(SYSV);
        if let Some(root) = o.root() {
            let mut option = std::ffi::OsString::from("--root=");
            option.push(root);
            tool.arg(option);
        }
        tool.args([verb, name.stem()]);
        if !o.quiet {
            if native {
                bu_sys::eprintln!(
                    "Synchronizing state of {} with SysV service script with {SYSV}.",
                    safe(&word)
                );
            } else {
                bu_sys::eprintln!(
                    "{} is not a native service, redirecting to systemd-sysv-install.",
                    safe(&word)
                );
            }
            let args = tool.get_args().map(|arg| arg.to_string_lossy());
            let args: Vec<_> = args.collect();
            bu_sys::eprintln!("Executing: {SYSV} {}", safe(&args.join(" ")));
        }
        let good = match tool.status() {
            Ok(status) => status.success(),
            Err(e) => {
                return fail(format!(
                    "Failed to execute {SYSV}: {}",
                    bu_sys::errno::reason(&e)
                ))
            }
        };
        if verb == "is-enabled" {
            answers.push(good);
            continue;
        }
        if !good {
            return Err(1);
        }
        if native {
            left.push(word);
        }
    }
    Ok((left, answers))
}

/// The answer of the manager for what it changed.
fn changes(found: &[Value]) -> Vec<Change> {
    let rows = found.iter().flat_map(Value::items);
    let row = |row: &Value| {
        let text = |n: usize| row.items().get(n).and_then(Value::text).unwrap_or_default();
        let file = PathBuf::from(text(1));
        let from = PathBuf::from(text(2));
        match text(0) {
            "symlink" => Change::Made(file, from),
            "unlink" => Change::Removed(file),
            "masked" => Change::Ignored(file),
            "destination not present" => Change::Absent(from, text(1).into()),
            "auxiliary unit failed" => Change::Auxiliary(text(1).into()),
            other => Change::Failed(Problem::Reference(format!("{} ({other})", text(1)))),
        }
    };
    rows.map(row).collect()
}

/// Prints what was done, and what was not.
fn tell(o: &Options, what: &str, changes: &[Change]) {
    let path = |path: &Path| safe(&path.to_string_lossy());
    for change in changes {
        let text = match change {
            // That is a wrong word, and not something that failed.
            Change::Failed(problem @ Problem::Relative(_)) => {
                bu_sys::eprintln!("{}", shown(problem));
                continue;
            }
            Change::Failed(problem) => {
                bu_sys::eprintln!(
                    "Failed to {what}{}: {}",
                    safe(&problem.at()),
                    shown(problem)
                );
                continue;
            }
            _ if o.quiet => continue,
            Change::Made(link, to) => {
                format!(
                    "Created symlink '{}' {} '{}'.",
                    path(link),
                    arrow(),
                    path(to)
                )
            }
            Change::Removed(file) => format!("Removed '{}'.", path(file)),
            Change::Ignored(file) => format!("Unit {} is masked, ignoring.", path(file)),
            Change::Auxiliary(unit) => {
                format!("Failed to enable auxiliary unit {}, ignoring.", safe(unit))
            }
            Change::Absent(file, unit) => format!(
                "Unit {} is added as a dependency to a non-existent unit {}.",
                path(file),
                safe(unit)
            ),
        };
        bu_sys::eprintln!("{text}");
    }
}

/// Why nothing was enabled or disabled.
const PLAIN: &str = "\
None of these units has a line in its [Install] section that says what to do
(WantedBy=, RequiredBy=, UpheldBy=, Alias=, or Also=, and for a template
DefaultInstance=), so there is nothing to enable or disable. Such a unit starts
when another one asks for it:
- by a link in the .wants/, .requires/, or .upholds/ directory of that unit
- as a dependency of it
- through its socket, path, or timer, over D-Bus, or from a udev rule
- in case of a template, under the name of an instance";

/// What a change of files needs over the bus.
struct Asked {
    method: &'static str,
    body: Vec<Value>,
}

fn preset_mode(o: &Options) -> &'static str {
    match o.preset {
        bu_unit::Mode::Full => "full",
        bu_unit::Mode::EnableOnly => "enable-only",
        bu_unit::Mode::DisableOnly => "disable-only",
    }
}

fn asked(o: &Options, verb: &str, names: &[String], target: &str) -> Asked {
    let names = Value::strings(names);
    let (runtime, force) = (Value::from(o.runtime), Value::from(o.force > 0));
    let mode = preset_mode(o);
    let (method, body) = match verb {
        "enable" => ("EnableUnitFiles", vec![names, runtime, force]),
        "disable" => (
            "DisableUnitFilesWithFlagsAndInstallInfo",
            vec![names, u64::from(o.runtime).into()],
        ),
        "reenable" => ("ReenableUnitFiles", vec![names, runtime, force]),
        "link" => ("LinkUnitFiles", vec![names, runtime, force]),
        "mask" => ("MaskUnitFiles", vec![names, runtime, force]),
        "unmask" => ("UnmaskUnitFiles", vec![names, runtime]),
        "revert" => ("RevertUnitFiles", vec![names]),
        "preset" => (
            "PresetUnitFilesWithMode",
            vec![names, mode.into(), runtime, force],
        ),
        "preset-all" => ("PresetAllUnitFiles", vec![mode.into(), runtime, force]),
        "set-default" => ("SetDefaultTarget", vec![target.into(), true.into()]),
        _ => (
            "AddDependencyUnitFiles",
            vec![names, target.into(), hook(verb).into(), runtime, force],
        ),
    };
    Asked { method, body }
}

/// The same as a request to Breenix's init, which changes its table for the services in it.
fn by_init(o: &Options, verb: &str, names: &[String], target: &str) -> bu_dbus::Result<Outcome> {
    let mut head = verb.to_owned();
    for (given, option) in [(o.runtime, " runtime=yes"), (o.force > 0, " force=yes")] {
        head += if given { option } else { "" };
    }
    if verb.starts_with("preset") {
        head += &format!(" presets={}", preset_mode(o));
    }
    // The target is meant for all of the names.
    let target = Some(target).filter(|target| !target.is_empty());
    let mut outcome = Outcome {
        installable: true,
        changes: Vec::new(),
    };
    for line in init::ask_for(&head, target, names, true)? {
        let words = init::words(&line);
        if let Some(e) = init::refusal(&words) {
            return Err(e);
        }
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let change = match words[..] {
            ["made", link, to] => Change::Made(link.into(), to.into()),
            ["removed", path] => Change::Removed(path.into()),
            ["masked", path] => Change::Ignored(path.into()),
            ["auxiliary", name] => Change::Auxiliary(name.into()),
            ["absent", path, name] => Change::Absent(path.into(), name.into()),
            ["failed", ref why @ ..] => {
                return Err(bu_dbus::Error::Says("Failed".into(), why.join(" ")))
            }
            ["no-install"] => {
                outcome.installable = false;
                continue;
            }
            [word @ ("enabled" | "disabled"), name] => {
                switched(o, name, word == "enabled");
                continue;
            }
            _ => continue,
        };
        outcome.changes.push(change);
    }
    Ok(outcome)
}

/// Tells what became of a service in the table of init.
fn switched(o: &Options, name: &str, enabled: bool) {
    if o.quiet {
        return;
    }
    let (word, starts) = match enabled {
        true => ("Enabled", "starts it"),
        false => ("Disabled", "does not start it"),
    };
    bu_sys::eprintln!("{word} {}: init {starts} with the system.", safe(name));
}

fn hook(verb: &str) -> &'static str {
    if verb == "add-wants" {
        "Wants"
    } else {
        "Requires"
    }
}

fn change(o: &Options, verb: &str, words: &[&str]) -> Did<u8> {
    let (first, rest) = words.split_first().unwrap_or((&"", &[]));
    let hangs = verb.starts_with("add-");
    let target = if hangs || verb == "set-default" {
        meant(o, verb, &[first], "target")?.remove(0)
    } else {
        String::new()
    };
    let words = match verb {
        "set-default" => &[][..],
        _ if hangs => rest,
        _ => words,
    };
    let names = meant(o, verb, words, "service")?;
    let some = !names.is_empty();
    let (names, _) = old_scripts(o, verb, names)?;
    if some && names.is_empty() {
        // The tool for the scripts has done it all, but the manager has to learn of it.
        if !o.direct() && !o.no_reload {
            let mut manager = Manager::open(o)?;
            manager.ask(o);
            other::reread(&mut manager, "Reload")?;
        }
        return Ok(0);
    }
    if o.direct() {
        return here(o, verb, &names, &target);
    }
    let what = match verb {
        "set-default" => "set default target".into(),
        "preset-all" => "preset all units".into(),
        _ if hangs => "add dependency".into(),
        _ => format!("{verb} unit"),
    };
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    if verb == "mask" {
        for name in &names {
            let load = manager.ask_unit(name, "LoadState");
            if load.is_ok_and(|load| load.text() == Some("not-found")) && !o.quiet {
                bu_sys::eprintln!("Unit {} does not exist, proceeding anyway.", safe(name));
            }
        }
    }
    let done = if manager.is_init() {
        by_init(o, verb, &names, &target)
    } else {
        let ask = asked(o, verb, &names, &target);
        manager.call(ask.method, ask.body).map(|found| Outcome {
            installable: found.first().and_then(Value::truth).unwrap_or(true),
            changes: changes(&found),
        })
    };
    let outcome = match done {
        Ok(outcome) => outcome,
        Err(e) => return refused(format!("Failed to {what}"), &e),
    };
    tell(o, &what, &outcome.changes);
    let hangers = verb == "enable" || verb == "disable" || verb == "reenable";
    if hangers && !outcome.installable && !o.quiet && !o.no_warn && !outcome.removed() {
        bu_sys::eprintln!("{PLAIN}");
    }
    still(o, verb, &names);
    // Breenix's init reads what it changed.
    if !o.no_reload && !manager.is_init() {
        other::reread(&mut manager, "Reload")?;
    }
    match verb {
        "disable" | "mask" => {
            let doing = if verb == "mask" {
                "Masking"
            } else {
                "Disabling"
            };
            for name in &names {
                manager.warn_triggers(o, name, doing);
            }
        }
        _ => {}
    }
    let then = match verb {
        "enable" => "start",
        "disable" | "mask" => "stop",
        "reenable" => "try-restart",
        _ if o.now => return alone(verb),
        _ => return Ok(0),
    };
    if !o.now {
        return Ok(0);
    }
    let mut single = Vec::new();
    for name in &names {
        let name = last(name);
        let template = Name::new(name).filter(|name| name.is_template());
        let Some((start, end)) = template.and(name.split_once('@')) else {
            single.push(name.to_owned());
            continue;
        };
        if verb == "enable" {
            if !o.quiet {
                bu_sys::eprintln!(
                    "Template unit is not supported by enable --now, skipping: {}",
                    safe(name)
                );
            }
            continue;
        }
        // Those that were made from it.
        let made = manager.units(&[], &[format!("{start}@*{end}")])?;
        single.extend(made.into_iter().map(|row| row.name));
    }
    if single.is_empty() {
        return Ok(0);
    }
    act::now(o, &mut manager, then, &single)
}

/// Tells which units a user has disabled that are enabled for every user.
fn still<S: AsRef<str>>(o: &Options, verb: &str, names: &[S]) {
    if verb != "disable" || !o.user() || o.far() || o.quiet || o.no_warn {
        return;
    }
    let Ok(units) = Units::new(None, Scope::Global) else {
        return;
    };
    let enabled = |name: &&str| {
        let state = Name::new(last(name)).and_then(|name| units.state(&name).ok());
        state.is_some_and(|state| state.name() == "enabled")
    };
    let names = names.iter().map(AsRef::as_ref).filter(enabled);
    let names: Vec<_> = names.map(safe).collect();
    if !names.is_empty() {
        bu_sys::eprintln!(
            "Still enabled for all users, and so started for this one as well: {}",
            names.join(", ")
        );
    }
}

/// What --now does for the other verbs.
fn alone(verb: &str) -> Did<u8> {
    if ["preset-all", "set-default", "add-wants", "add-requires"].contains(&verb) {
        return Ok(0);
    }
    fail("--now can only be used with verb enable, disable, reenable, or mask.")
}

/// The same with the files alone.
fn here(o: &Options, verb: &str, names: &[String], target: &str) -> Did<u8> {
    let hangs = verb.starts_with("add-");
    let what = match verb {
        "set-default" => "set default unit".into(),
        "preset-all" => "preset unit".into(),
        _ if hangs => "add dependency on unit".into(),
        _ => format!("{verb} unit"),
    };
    let units = units(o, &what)?;
    let how = How {
        runtime: o.runtime,
        force: o.force > 0,
    };
    let names: Vec<&str> = names.iter().map(|name| &**name).collect();
    let hangers = verb == "enable" || verb == "disable" || verb == "reenable";
    let table = if hangers {
        in_table(o)?
    } else {
        System::default()
    };
    let mut services = Vec::new();
    let mut files = Vec::new();
    for name in names {
        match own(&table, &units, name) {
            Some(_) if o.runtime => return fail(format!(
                "Failed to {what}: {} is in the table of init, which has no list for one run of the system. Leave --runtime out.",
                safe(name)
            )),
            Some(service) => services.push(service),
            None => files.push(name),
        }
    }
    let names = files;
    let outcome = match verb {
        // All of them are in the table.
        _ if names.is_empty() && !services.is_empty() => Outcome {
            installable: true,
            changes: Vec::new(),
        },
        "enable" => units.enable(&names, how),
        "disable" => units.disable(&names, how),
        "reenable" => units.reenable(&names, how),
        "link" => units.link_files(&names, how),
        "mask" => units.mask(&names, how),
        "unmask" => units.unmask(&names, how),
        "revert" => units.revert(&names),
        "preset" => units.preset(&names, o.preset, how),
        "preset-all" => units.preset_all(o.preset, how),
        "set-default" => units.set_default(target),
        _ => units.depend(target, &names, &hook(verb).to_ascii_lowercase(), how),
    };
    notes(&units);
    tell(o, &what, &outcome.changes);
    let failed = match verb {
        // A unit that cannot be enabled is told, and is no failure among all of them.
        "preset-all" => outcome.unwritten(),
        "disable" => outcome.failed(),
        _ => outcome.failed_or_missing(),
    };
    if failed {
        return Err(1);
    }
    for service in services {
        let on = verb != "disable";
        if let Err(e) = table.enable(&service.name, on) {
            return fail(format!(
                "Failed to {what}: {}",
                safe(&bu_sys::errno::reason(&e))
            ));
        }
        if service.enabled != on {
            switched(o, &service.unit(), on);
        }
    }
    if hangers && !outcome.installable && !o.quiet && !o.no_warn && !outcome.removed() {
        bu_sys::eprintln!("{PLAIN}");
    }
    still(o, verb, &names);
    if verb == "set-default" && !o.quiet {
        match units.default() {
            Ok(now) if now.as_str() != target => bu_sys::eprintln!(
                "Note: \"{now}\" is the default unit (possibly a runtime override)."
            ),
            _ => {}
        }
    }
    if o.now && !hangers && verb != "mask" {
        return alone(verb);
    }
    if o.now {
        return fail("--now cannot be used when systemd is not running or in conjunction with --root=/--global, refusing.");
    }
    Ok(0)
}

fn default(o: &Options) -> Did<u8> {
    let what = "Failed to get default target";
    let name = if o.direct() {
        let units = units(o, "get default target")?;
        match units.default() {
            Ok(name) => name.to_string(),
            Err(Problem::Missing(name)) if name == "default.target" && is_breenix(o) => {
                DEFAULT.into()
            }
            Err(Problem::Missing(_)) => return fail(format!("{what}: No such file or directory")),
            Err(e) => return fail(format!("{what}: {}", shown(&e))),
        }
    } else {
        match Manager::open(o)?.word("GetDefaultTarget", vec![]) {
            Ok(name) => name,
            Err(e) => return refused(what, &e),
        }
    };
    if !o.quiet {
        bu_sys::println!("{}", safe(&name));
    }
    Ok(0)
}

/// Tells what is wrong with the folder of --root.
fn rooted(o: &Options) -> Did<()> {
    if let Some(root) = o.root().filter(|root| !root.is_dir()) {
        let why = match fs::metadata(root) {
            Ok(_) => "Not a directory".into(),
            Err(e) => bu_sys::errno::reason(&e),
        };
        return fail(format!(
            "Failed to initialize unit search paths for root directory {}: {why}",
            safe(&root.to_string_lossy())
        ));
    }
    Ok(())
}

fn are_enabled(o: &Options, words: &[&str]) -> Did<u8> {
    rooted(o)?;
    let names = meant(o, "is-enabled", words, "service")?;
    let (names, answers) = old_scripts(o, "is-enabled", names)?;
    let mut good = false;
    let mut found = false;
    for answer in answers {
        (good, found) = (good || answer, true);
        if !o.quiet {
            bu_sys::println!("{}", if answer { "enabled" } else { "disabled" });
        }
    }
    let failed = |name: &str, why: &dyn std::fmt::Display| {
        fail(format!(
            "Failed to get unit file state for {}: {}",
            safe(name),
            safe(why.to_string().trim_end_matches('.'))
        ))
    };
    let files = o.direct();
    let units = files.then(|| units(o, "get unit file state")).transpose()?;
    let table = in_table(o)?;
    let mut manager = (!files && !names.is_empty())
        .then(|| Manager::open(o))
        .transpose()?;
    for name in &names {
        let service = units.as_ref().and_then(|units| own(&table, units, name));
        let state = match (&units, &mut manager) {
            (Some(units), _) if service.is_some() => {
                service.map_or("", |service| state(units, service)).into()
            }
            (Some(units), _) => {
                let state = match Name::new(name) {
                    Some(name) => units.state(&name),
                    None => Err(Problem::Argument),
                };
                notes(units);
                let other = |name: &str| {
                    let name = name.strip_suffix(".target");
                    name.is_some_and(|name| OTHERS.contains(&name)) && is_breenix(o)
                };
                match state {
                    Ok(State::NotFound) if other(name) => State::Alias.name().to_owned(),
                    Ok(state) => state.name().to_owned(),
                    Err(e) => return failed(name, &e),
                }
            }
            (_, Some(manager)) => match manager.word("GetUnitFileState", vec![(**name).into()]) {
                Ok(state) => state,
                Err(e) if ["FileNotFound", "NoSuchUnit", "NoSuchUnitFile"].contains(&e.name()) => {
                    State::NotFound.name().into()
                }
                Err(e) => {
                    init::tell(&e);
                    return failed(name, &e);
                }
            },
            _ => break,
        };
        let starts = [
            "enabled",
            "enabled-runtime",
            "static",
            "alias",
            "indirect",
            "generated",
            "transient",
        ];
        good |= starts.contains(&&*state);
        found |= state != State::NotFound.name();
        if o.quiet {
            continue;
        }
        bu_sys::println!("{}", safe(&state));
        if let Some(manager) = manager.as_mut().filter(|_| o.full) {
            let body = vec![(**name).into(), o.runtime.into()];
            if let Ok(links) = manager.call("GetUnitFileLinks", body) {
                for link in links.first().map(Value::words).unwrap_or_default() {
                    bu_sys::println!("  {}", safe(link));
                }
            }
        }
    }
    Ok(match (good, found) {
        (true, _) => 0,
        (_, true) => 1,
        _ => 4,
    })
}

fn list(o: &Options, words: &[&str]) -> Did<u8> {
    let patterns: Vec<_> = if o.with_dependencies && !o.direct() {
        let mut manager = Manager::open(o)?;
        let names = manager.names(o, words, "service")?;
        manager.with_dependencies(o, names)?
    } else {
        words.iter().map(|&word| word.to_owned()).collect()
    };
    let what = "Failed to get unit file list";
    let fits = |name: &str| {
        let kind = name.rsplit('.').next().unwrap_or_default();
        (o.types.is_empty() || o.types.iter().any(|t| t == kind))
            && (patterns.is_empty() || patterns.iter().any(|p| matches(p, name)))
    };
    // The name, the state, and what a preset says, if one can say anything.
    let mut found: Vec<(String, String, Option<String>)> = Vec::new();
    if o.direct() {
        let units = units(o, "get unit file list")?;
        // Init starts each service of its table that nobody has disabled.
        for service in in_table(o)?.services {
            let state = state(&units, &service);
            // What masks it is in the list of files.
            let masked = state.starts_with("masked");
            if service.definition.is_some() && !masked && fits(&service.unit()) {
                found.push((service.unit(), state.into(), Some("enabled".into())));
            }
        }
        let table = found.len();
        for (name, state, rule) in units.list(fits) {
            if found[..table].iter().any(|(own, ..)| own == name.as_str()) {
                continue;
            }
            let rule = rule.map(|rule| rule.name().to_owned());
            found.push((name.to_string(), state.name().into(), rule));
        }
        notes(&units);
    } else {
        let mut manager = Manager::open(o)?;
        let body = vec![Value::strings(&o.states), Value::strings(&patterns)];
        let rows = match manager.call("ListUnitFilesByPatterns", body) {
            Ok(rows) => rows,
            Err(e) => return refused(what, &e),
        };
        let asked = manager.is_init();
        // The manager does not tell this with a list. The files of this system do.
        let units = (o.here() || o.capsule()).then(|| Units::new(None, o.place.scope).ok());
        let units = units.flatten();
        let presets = units.as_ref().map(Units::presets);
        for row in rows.first().map(Value::items).unwrap_or_default() {
            let text = |n: usize| row.items().get(n).and_then(Value::text).unwrap_or_default();
            let (name, state) = (last(text(0)), text(1));
            let fixed = ["static", "alias", "generated", "transient"].contains(&state);
            let rule = match (&presets, Name::new(name)) {
                // Init tells it, but for its table, whose services all start if nobody disables one.
                _ if asked && !text(2).is_empty() => Some(text(2).into()),
                _ if asked => (!fixed && !["masked", "masked-runtime"].contains(&state))
                    .then(|| "enabled".into()),
                (Some(presets), Some(name)) if !fixed => Some(presets.rule(&name).name().into()),
                _ => None,
            };
            found.push((name.into(), state.into(), rule));
        }
    }
    found
        .retain(|(name, state, _)| fits(name) && (o.states.is_empty() || o.states.contains(state)));
    found.sort_by(|a, b| lists::by_name(&a.0, &b.0));
    if o.output.starts_with("json") {
        let row = |(name, state, rule): &(String, String, Option<String>)| {
            let rule = rule.as_deref().map_or(Json::Null, Json::from);
            vec![
                ("unit_file", Json::from(&**name)),
                ("state", Json::from(&**state)),
                ("preset", rule),
            ]
        };
        lists::print_json(o, &found.iter().map(row).collect::<Vec<_>>())?;
        return Ok(u8::from(found.is_empty()));
    }
    let rows = found.iter().map(|(name, state, rule)| {
        let rule = rule.clone().unwrap_or("-".into());
        vec![safe(name), state.clone(), rule]
    });
    let rows: Vec<_> = rows.collect();
    let legend = o.legend.unwrap_or(!o.quiet);
    let mut out = Vec::new();
    let heads = &["UNIT FILE", "STATE", "PRESET"][..];
    if table(&mut out, legend.then_some(heads), &[], &rows).is_err() {
        return Err(1);
    }
    let mut text = String::from_utf8_lossy(&out).into_owned();
    let paint = Paint::new();
    if paint.on() {
        text = painted(&paint, &text, legend, &found);
    }
    if legend {
        text += &format!("\n{} unit files listed.\n", rows.len());
    }
    page(o, &text)?;
    Ok(u8::from(found.is_empty()))
}

/// The table with its states in colors, which would have taken columns in it.
fn painted(
    paint: &Paint,
    text: &str,
    legend: bool,
    rows: &[(String, String, Option<String>)],
) -> String {
    let mut out = String::new();
    for (n, line) in text.lines().enumerate() {
        let row = n.checked_sub(usize::from(legend)).and_then(|n| rows.get(n));
        let color = |state: &str| match state {
            "enabled" => "active",
            "masked" | "masked-runtime" | "disabled" | "bad" => "failed",
            "static" | "alias" | "indirect" | "generated" | "transient" => "inactive",
            _ => "activating",
        };
        let place = row.and_then(|(name, state, _)| {
            let after = safe(name).len();
            let at = after + line.get(after..)?.find(&**state)?;
            Some((at, at + state.len(), color(state)))
        });
        match place {
            Some((from, to, color)) => {
                out += &line[..from];
                out += &paint.state(color, &line[from..to]);
                out += &line[to..];
            }
            None => out += line,
        }
        out.push('\n');
    }
    out
}

/// A file that a manager names, which can be one that belongs to somebody else: no pipe that
/// nobody writes to, and no more than a unit file can have.
fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    const MOST: u64 = 16 << 20;
    // The link that masks a template.
    if fs::canonicalize(path).is_ok_and(|real| real == Path::new("/dev/null")) {
        return Ok(Vec::new());
    }
    let below = bu_sys::below::Below::new(Path::new("/"))?;
    below.read(path, MOST)
}

/// Where the files of a template are, as a manager says it of a unit. One that is masked has the link.
fn template(o: &Options, name: &Name) -> Did<Properties> {
    let files = match units(o, "get unit files")?.files(name) {
        Ok(files) => files,
        Err(Problem::Masked(link)) => vec![link],
        Err(_) => Vec::new(),
    };
    let mut files = files.iter().map(|path| path.to_string_lossy().into_owned());
    let main = files.next().unwrap_or_default();
    let more: Vec<_> = files.collect();
    Ok(Properties(vec![
        ("FragmentPath".into(), main.as_str().into()),
        ("DropInPaths".into(), Value::strings(&more)),
    ]))
}

pub fn cat(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let names = manager.names(o, words, "service")?;
    let names = manager.with_dependencies(o, names)?;
    let mut text = String::new();
    let mut status = 0;
    let color = bu_page::colors();
    // An empty line stands between files alone.
    let mut some = false;
    manager.look(&names);
    for name in names {
        // The manager knows only what is made from a template.
        let own = match Name::new(&name).filter(Name::is_template) {
            Some(name) => Ok(template(o, &name)?),
            None => manager.unit_properties(&name),
        };
        let own = match own {
            Ok(own) => own,
            Err(e) => {
                page(o, &text)?;
                return refused("Failed to get properties", &e);
            }
        };
        if own.text("LoadState") == "masked" {
            let line = format!("# Unit {} is masked", safe(&name));
            text += &match color {
                true => format!("\x1b[0;35m{line}\x1b[0m.\n"),
                false => line + ".\n",
            };
            continue;
        }
        let mut paths = own.words("DropInPaths");
        let main = own.text("FragmentPath");
        if !main.is_empty() {
            paths.insert(0, main);
        }
        if !own.text("TableState").is_empty() {
            let gap = if some { "\n" } else { "" };
            match crate::list::stanza(name.trim_end_matches(".service")) {
                Ok(stanza) => {
                    text += &format!("{gap}{stanza}");
                    some = true;
                }
                Err(e) => {
                    bu_sys::eprintln!(
                        "No files found for {}: {}",
                        safe(&name),
                        bu_sys::errno::reason(&e)
                    );
                    status = 1;
                }
            }
            continue;
        }
        if paths.is_empty() {
            bu_sys::eprintln!("No files found for {}.", safe(&name));
            status = 1;
            continue;
        }
        if own.is("NeedDaemonReload") && !o.no_warn {
            let user = if o.user() { " --user" } else { "" };
            bu_sys::eprintln!(
                "# Warning: {} changed on disk, the version {} has loaded is outdated.\n\
                 # This output shows the current version of the unit's original fragment and drop-in files.\n\
                 # If fragments or drop-ins were added or removed, they are not properly reflected in this output.\n\
                 # Run 'systemctl{user} daemon-reload' to reload units.",
                safe(&name),
                if manager.is_init() { "init" } else { "systemd" }
            );
        }
        for path in paths {
            if some {
                text.push('\n');
            }
            some = true;
            let head = format!("# {}", safe(path));
            text += &if color {
                format!("\x1b[0;34m{head}\x1b[0m\n")
            } else {
                head + "\n"
            };
            match read(Path::new(path)) {
                Ok(file) => {
                    text += &String::from_utf8_lossy(&file);
                    if !text.ends_with('\n') {
                        text.push('\n');
                    }
                }
                Err(e) => {
                    bu_sys::eprintln!(
                        "Failed to open {}: {}",
                        safe(path),
                        bu_sys::errno::reason(&e)
                    );
                    status = 1;
                }
            }
        }
    }
    page(o, &text)?;
    Ok(status)
}
