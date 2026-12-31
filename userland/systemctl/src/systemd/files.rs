//! Unit files: enabling, masking, linking, and listing them, over the bus or below --root alone.
use super::{
    absolute, act, arrow, fail, is_glob, lists,
    manager::{refused, Manager},
    matches, other, page,
    status::Paint,
    Did, Options,
};
use crate::{list::table, safe};
use bu_dbus::Value;
use bu_json::Json;
use bu_unit::{Change, How, Name, Outcome, Problem, Scope, State, Units};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// What takes over units that have a script of their own in /etc/init.d.
const SYSV: &str = "/usr/lib/systemd/systemd-sysv-install";

/// Whether the files are worked on here, and not by the service manager.
fn direct(o: &Options) -> bool {
    let wanted = std::env::var("SYSTEMCTL_INSTALL_CLIENT_SIDE").is_ok_and(|v| v == "1");
    o.root.is_some()
        || o.global
        || super::offline()
        || (o.host.is_none() && (wanted || (!o.user && !super::booted())))
}

pub fn scope(o: &Options) -> Scope {
    match (o.global, o.user) {
        (true, _) => Scope::Global,
        (_, true) => Scope::User,
        _ => Scope::System,
    }
}

fn units(o: &Options, what: &str) -> Did<Units> {
    // The files of a user are in no other system than this.
    let units = match (&o.root, scope(o)) {
        (Some(_), Scope::User) => Err(Problem::Argument),
        (root, scope) => Units::new(root.as_deref(), scope),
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
    if skipped || !known || scope(o) != Scope::System || o.host.is_some() {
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
        let root = o.root.as_deref().unwrap_or(Path::new("/"));
        let script = root.join("etc/init.d").join(name.stem());
        if !script.exists() || (native && verb == "is-enabled") {
            left.push(word);
            continue;
        }
        let mut tool = Command::new(SYSV);
        if let Some(root) = &o.root {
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

fn asked(o: &Options, verb: &str, names: &[String], target: &str) -> Asked {
    let names = Value::strings(names);
    let (runtime, force) = (Value::from(o.runtime), Value::from(o.force > 0));
    let mode = match o.preset {
        bu_unit::Mode::Full => "full",
        bu_unit::Mode::EnableOnly => "enable-only",
        bu_unit::Mode::DisableOnly => "disable-only",
    };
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
        // The tool for the scripts has done it all.
        return Ok(0);
    }
    if direct(o) {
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
    let ask = asked(o, verb, &names, &target);
    let found = match manager.call(ask.method, ask.body) {
        Ok(found) => found,
        Err(e) => return refused(format!("Failed to {what}"), &e),
    };
    let outcome = Outcome {
        installable: found.first().and_then(Value::truth).unwrap_or(true),
        changes: changes(&found),
    };
    tell(o, &what, &outcome.changes);
    let hangers = verb == "enable" || verb == "disable" || verb == "reenable";
    if hangers && !outcome.installable && !o.quiet && !o.no_warn && !outcome.removed() {
        bu_sys::eprintln!("{PLAIN}");
    }
    still(o, verb, &names);
    if !o.no_reload {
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
    let names: Vec<_> = names.iter().map(|name| last(name).to_owned()).collect();
    act::now(o, &mut manager, then, &names)
}

/// Tells which units a user has disabled that are enabled for every user.
fn still<S: AsRef<str>>(o: &Options, verb: &str, names: &[S]) {
    if verb != "disable" || !o.user || o.global || o.quiet || o.no_warn {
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
    let outcome = match verb {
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
        "preset-all" => false,
        "disable" => outcome.failed(),
        _ => outcome.failed_or_missing(),
    };
    if failed {
        return Err(1);
    }
    let hangers = verb == "enable" || verb == "disable" || verb == "reenable";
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
    let name = if direct(o) {
        let units = units(o, "get default target")?;
        match units.default() {
            Ok(name) => name.to_string(),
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
    if let Some(root) = o.root.as_deref().filter(|root| !root.is_dir()) {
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
    let files = direct(o);
    let units = files.then(|| units(o, "get unit file state")).transpose()?;
    let mut manager = (!files && !names.is_empty())
        .then(|| Manager::open(o))
        .transpose()?;
    for name in &names {
        let state = match (&units, &mut manager) {
            (Some(units), _) => {
                let state = match Name::new(name) {
                    Some(name) => units.state(&name),
                    None => Err(Problem::Argument),
                };
                notes(units);
                match state {
                    Ok(state) => state.name().to_owned(),
                    Err(e) => return failed(name, &e),
                }
            }
            (_, Some(manager)) => match manager.word("GetUnitFileState", vec![(**name).into()]) {
                Ok(state) => state,
                Err(e) if ["FileNotFound", "NoSuchUnit", "NoSuchUnitFile"].contains(&e.name()) => {
                    State::NotFound.name().into()
                }
                Err(e) => return failed(name, &e),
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
        bu_sys::println!("{state}");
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
    let patterns: Vec<_> = if o.with_dependencies && !direct(o) {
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
    if direct(o) {
        let units = units(o, "get unit file list")?;
        for (name, state, rule) in units.list(fits) {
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
        // The manager does not tell this with a list. The files of this system do.
        let units = match o.host {
            Some(_) => None,
            None => Units::new(None, scope(o)).ok(),
        };
        let presets = units.as_ref().map(Units::presets);
        for row in rows.first().map(Value::items).unwrap_or_default() {
            let text = |n: usize| row.items().get(n).and_then(Value::text).unwrap_or_default();
            let (name, state) = (last(text(0)), text(1));
            let fixed = ["static", "alias", "generated", "transient"].contains(&state);
            let rule = match (&presets, Name::new(name)) {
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

pub fn cat(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    if o.host.is_some() {
        return fail("Option --host cannot be used with 'cat'");
    }
    let names = manager.names(o, words, "service")?;
    let names = manager.with_dependencies(o, names)?;
    let mut text = String::new();
    let mut status = 0;
    let color = bu_page::colors();
    for name in names {
        let own = match manager.unit_properties(&name) {
            Ok(own) => own,
            Err(e) => {
                page(o, &text)?;
                return refused("Failed to get properties", &e);
            }
        };
        let mut paths = own.words("DropInPaths");
        let main = own.text("FragmentPath");
        if !main.is_empty() {
            paths.insert(0, main);
        }
        if paths.is_empty() {
            bu_sys::eprintln!("No files found for {}.", safe(&name));
            status = 1;
            continue;
        }
        if own.is("NeedDaemonReload") && !o.no_warn {
            let user = if o.user { " --user" } else { "" };
            bu_sys::eprintln!(
                "# Warning: {} changed on disk, the version systemd has loaded is outdated.\n\
                 # This output shows the current version of the unit's original fragment and drop-in files.\n\
                 # If fragments or drop-ins were added or removed, they are not properly reflected in this output.\n\
                 # Run 'systemctl{user} daemon-reload' to reload units.",
                safe(&name)
            );
        }
        for path in paths {
            if !text.is_empty() {
                text.push('\n');
            }
            let head = format!("# {}", safe(path));
            text += &if color {
                format!("\x1b[0;34m{head}\x1b[0m\n")
            } else {
                head + "\n"
            };
            match fs::read(path) {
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
