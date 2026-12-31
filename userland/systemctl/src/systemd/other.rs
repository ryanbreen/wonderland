//! The other things that a service manager can be asked: signals, resources, freezing, the
//! environment, properties, the log, and mounts.
use super::{
    fail,
    manager::{refused, Manager, SYSTEMD},
    status, times, Did, Options,
};
use crate::safe;
use bu_dbus::{Bus, Object, Value};
use bu_json::Json;
use std::ffi::OsStr;

/// A number for a signal, as decimal, or with 0x as hexadecimal.
pub fn number(text: &str) -> Option<i32> {
    match text.strip_prefix("0x") {
        Some(hex) => i32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// The signal of a name or number, for --signal.
pub fn signal(value: &str) -> Did<i32> {
    let all = || (1..=64).filter_map(bu_privilege::signal_name).zip(1..);
    match value {
        "help" => {
            bu_sys::println!("0");
            for (name, _) in all() {
                bu_sys::println!("{}", name.trim_start_matches("SIG"));
            }
            return Err(0);
        }
        "list" => {
            bu_sys::println!("SIGNAL NAME");
            for (name, number) in all() {
                let gap = if name.starts_with("SIG") { "" } else { "SIG" };
                bu_sys::println!("{number:<6} {gap}{name}");
            }
            return Err(0);
        }
        _ => {}
    }
    let found = bu_privilege::signal_number(OsStr::new(value)).filter(|&n| n > 0);
    found.map_or_else(
        || {
            fail(format!(
                "Failed to parse signal string \"{}\".",
                safe(value)
            ))
        },
        Ok,
    )
}

/// Has the manager read its files again, or start itself anew.
pub fn reread(manager: &mut Manager, method: &str) -> Did<()> {
    match manager.call(method, vec![]) {
        Ok(_) => Ok(()),
        // It closes the connection when it starts anew.
        Err(bu_dbus::Error::Io(e))
            if method == "Reexecute" && e.kind() != std::io::ErrorKind::TimedOut =>
        {
            Ok(())
        }
        Err(e) if e.name() == "NoReply" && method == "Reexecute" => Ok(()),
        Err(e) if method == "Reexecute" => refused("Reexecute daemon failed", &e),
        Err(e) => refused("Reload daemon failed", &e),
    }
}

pub fn reload(o: &Options, verb: &str) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    let method = if verb == "daemon-reexec" {
        "Reexecute"
    } else {
        "Reload"
    };
    reread(&mut manager, method)?;
    Ok(0)
}

pub fn reset_failed(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    if words.is_empty() {
        return match manager.call("ResetFailed", vec![]) {
            Ok(_) => Ok(0),
            Err(e) => refused("Failed to execute operation", &e),
        };
    }
    let names = manager.names(o, words, "service")?;
    each(&names, |name| {
        manager
            .call("ResetFailedUnit", vec![name.into()])
            .or_else(|e| {
                let name = safe(name);
                refused(format!("Failed to reset failed state of unit {name}"), &e)
            })
    })
}

/// Does a thing for each name, and gives the status of the first one that fails.
fn each<T>(names: &[String], mut work: impl FnMut(&str) -> Did<T>) -> Did<u8> {
    let mut status = 0;
    for name in names {
        if let Err(code) = work(name) {
            status = if status == 0 { code } else { status };
        }
    }
    Ok(status)
}

pub fn whoami(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let own = std::process::id().to_string();
    let words = if words.is_empty() {
        &[&*own][..]
    } else {
        words
    };
    let mut status = 0;
    for word in words {
        let Some(pid) = word.parse().ok().filter(|&pid: &u32| pid > 0) else {
            return fail(format!("Invalid PID specified: {}", safe(word)));
        };
        match status::unit_of(&mut manager, pid) {
            Ok(name) => bu_sys::println!("{}", safe(&name)),
            Err(code) => status = code,
        }
    }
    Ok(status)
}

pub fn cancel(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    if words.is_empty() {
        return match manager.call("ClearJobs", vec![]) {
            Ok(_) => Ok(0),
            Err(e) => refused("Failed to execute operation", &e),
        };
    }
    let mut status = 0;
    for word in words {
        let id = word.parse::<u32>().ok().filter(|&id| id > 0);
        let Some(id) = id else {
            return fail(format!(
                "Failed to parse job id \"{}\": Invalid argument",
                safe(word)
            ));
        };
        if let Err(e) = manager.call("CancelJob", vec![id.into()]) {
            bu_sys::eprintln!(
                "Failed to cancel job {id}, ignoring: {}",
                safe(&e.to_string())
            );
            status = 1;
        }
    }
    Ok(status)
}

pub fn kill(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    let whom = o.whom.as_deref().unwrap_or("all");
    // With --fail it is an error that nothing was there to get the signal.
    let whom = if o.fail && !whom.ends_with("-fail") {
        format!("{whom}-fail")
    } else {
        whom.to_owned()
    };
    let signal = o.signal.unwrap_or(15);
    let names = manager.names(o, words, "service")?;
    each(&names, |name| {
        let mut body = vec![name.into(), (*whom).into(), signal.into()];
        let method = match o.kill_value {
            Some(value) => {
                body.push(value.into());
                "QueueSignalUnit"
            }
            None => "KillUnit",
        };
        let done = manager.call(method, body);
        done.or_else(|e| refused(format!("Failed to kill unit {}", safe(name)), &e))
    })
}

pub fn clean(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    let usual = ["cache", "runtime", "fdstore"].map(String::from);
    let what = if o.what.is_empty() {
        &usual[..]
    } else {
        &o.what
    };
    let names = manager.names(o, words, "service")?;
    held(&mut manager, "clean", &names, |manager, name| {
        let body = vec![name.into(), Value::strings(what)];
        manager.call("CleanUnit", body)?;
        // It is done when the unit is inactive again.
        while matches!(&*manager.active(name)?, "maintenance") {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Ok(())
    })
}

/// Keeps each unit in the memory of the manager while something is done with it.
fn held(
    manager: &mut Manager,
    verb: &str,
    names: &[String],
    mut work: impl FnMut(&mut Manager, &str) -> bu_dbus::Result<()>,
) -> Did<u8> {
    each(names, |name| {
        let shown = safe(name);
        if let Err(e) = manager.hold(name, true) {
            return refused(format!("Failed to add reference to unit {shown}"), &e);
        }
        let done = work(manager, name);
        let _ = manager.hold(name, false);
        done.or_else(|e| refused(format!("Failed to {verb} unit {shown}"), &e))
    })
}

pub fn freeze(o: &Options, verb: &str, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    let names = manager.names(o, words, "service")?;
    let method = if verb == "freeze" {
        "FreezeUnit"
    } else {
        "ThawUnit"
    };
    held(&mut manager, verb, &names, |manager, name| {
        manager.call(method, vec![name.into()]).map(|_| ())
    })
}

/// The levels of syslog(3).
const LEVELS: [&str; 8] = [
    "emerg", "alert", "crit", "err", "warning", "notice", "info", "debug",
];

/// The name of a level that is given by name or number.
fn level(word: &str) -> Did<String> {
    let number = word.parse::<usize>().ok().and_then(|n| LEVELS.get(n));
    if number.is_some() || LEVELS.contains(&word) {
        return Ok(number.map_or(word, |name| name).into());
    }
    fail(format!("\"{}\" is not a valid log level.", safe(word)))
}

const CONTROL: Object = Object {
    at: SYSTEMD,
    path: "/org/freedesktop/LogControl1",
    interface: "org.freedesktop.LogControl1",
};

/// Shows or sets how much a program logs, and where.
fn control(bus: &mut Bus, object: Object, what: &str, value: Option<&str>) -> Did<u8> {
    let (name, noun) = match what {
        "level" => ("LogLevel", "log level"),
        _ => ("LogTarget", "log target"),
    };
    let at = safe(object.at);
    let Some(value) = value else {
        return match bus.get(object, name) {
            Ok(value) => {
                bu_sys::println!("{}", safe(value.text().unwrap_or_default()));
                Ok(0)
            }
            Err(e) => refused(format!("Failed to get {noun} of {at}"), &e),
        };
    };
    let value = if what == "level" {
        level(value)?
    } else {
        value.to_owned()
    };
    let text = safe(&value);
    match bus.set(object, name, (*value).into()) {
        Ok(()) => Ok(0),
        Err(e) => refused(format!("Failed to set {noun} of {at} to {text}"), &e),
    }
}

pub fn log(o: &Options, verb: &str, words: &[&str]) -> Did<u8> {
    let what = verb.trim_start_matches("log-");
    let mut manager = Manager::open(o)?;
    if !words.is_empty() {
        manager.ask(o);
    }
    match manager.bus() {
        Ok(bus) => control(bus, CONTROL, what, words.first().copied()),
        Err(e) => refused("Failed to connect to the bus", &e),
    }
}

pub fn service_log(o: &Options, verb: &str, words: &[&str]) -> Did<u8> {
    let what = verb.trim_start_matches("service-log-");
    let name = super::single(o, words[0], "service")?;
    let mut manager = Manager::open(o)?;
    let own = match manager.unit_properties(&name) {
        Ok(own) => own,
        Err(e) => return refused("Failed to get properties", &e),
    };
    let at = own.text("BusName");
    let name = safe(&name);
    if own.text("LoadState") == "not-found" {
        return fail(format!("Unit {name} not found."));
    }
    if at.is_empty() {
        return fail(format!(
            "Unit {name} doesn't declare BusName=.\n\
             Hint: only a service that names itself on the bus and has the interface of\n      \
             org.freedesktop.LogControl1(5) there can be asked."
        ));
    }
    let bus = match manager.others() {
        Ok(bus) => bus,
        Err(e) => return refused("Failed to connect to the bus", &e),
    };
    bus.interactive = !o.no_ask && words.len() > 1;
    control(bus, Object { at, ..CONTROL }, what, words.get(1).copied())
}

pub fn watchdogs(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let Some(word) = words.first() else {
        return match manager.property("ServiceWatchdogs") {
            Ok(on) => {
                let on = on.truth() == Some(true);
                bu_sys::println!("{}", if on { "yes" } else { "no" });
                Ok(0)
            }
            Err(e) => refused("Failed to get service-watchdog state", &e),
        };
    };
    let on = match *word {
        "yes" | "true" | "1" | "on" | "y" | "t" => true,
        "no" | "false" | "0" | "off" | "n" | "f" => false,
        _ => return fail("Failed to parse service-watchdogs argument: Invalid argument"),
    };
    manager.ask(o);
    match manager.set("ServiceWatchdogs", on.into()) {
        Ok(()) => Ok(0),
        Err(e) => refused("Failed to set service-watchdog state", &e),
    }
}

/// A variable as a shell can read it: `$'…'` around a value with anything but plain characters.
fn assignment(line: &str) -> String {
    let (name, value) = line.split_once('=').unwrap_or((line, ""));
    let plain = |c: char| c.is_alphanumeric() || "-_./:,=@%+~^".contains(c);
    if value.chars().all(plain) {
        return line.into();
    }
    let mut out = format!("{name}=$'");
    for c in value.chars() {
        match c {
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            '\r' => out += "\\r",
            '\'' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => {
                for b in c.to_string().bytes() {
                    out += &format!("\\{b:03o}");
                }
            }
            c => out.push(c),
        }
    }
    out + "'"
}

pub fn environment(o: &Options) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let found = match manager.property("Environment") {
        Ok(found) => found,
        Err(e) => return refused("Failed to get environment", &e),
    };
    if o.output.starts_with("json") {
        let pairs = found.words().into_iter().filter_map(|w| w.split_once('='));
        let pairs = pairs.map(|(name, value)| (name, Json::from(value)));
        return super::lists::print_object(o, &pairs.collect::<Vec<_>>());
    }
    let lines = found.words().into_iter().map(assignment);
    let lines: String = lines.map(|line| line + "\n").collect();
    super::page(o, &lines)?;
    Ok(0)
}

pub fn set_environment(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    match manager.call("SetEnvironment", vec![Value::strings(words)]) {
        Ok(_) => Ok(0),
        Err(e) => refused("Failed to set environment", &e),
    }
}

pub fn unset_environment(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    match manager.call("UnsetEnvironment", vec![Value::strings(words)]) {
        Ok(_) => Ok(0),
        Err(e) => refused("Failed to set environment", &e),
    }
}

pub fn import_environment(o: &Options, words: &[&str]) -> Did<u8> {
    let named = |name: &str| {
        let first = name.bytes().next().is_some_and(|b| !b.is_ascii_digit());
        first && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    let mut list = Vec::new();
    if words.is_empty() {
        bu_sys::eprintln!(
            "Calling import-environment without a list of variable names is deprecated."
        );
        for (name, value) in std::env::vars_os() {
            // What the manager would refuse is left out.
            if let (Some(name), Some(value)) = (name.to_str(), value.to_str()) {
                if named(name)
                    && !value.contains(|c: char| c.is_control() && c != '\n' && c != '\t')
                {
                    list.push(format!("{name}={value}"));
                }
            }
        }
    }
    for word in words {
        if !named(word) {
            return fail(format!(
                "Not a valid environment variable name: {}",
                safe(word)
            ));
        }
        match std::env::var_os(word) {
            None => bu_sys::eprintln!("Environment variable ${word} not set, ignoring."),
            Some(value) => match value.to_str() {
                Some(value) => list.push(format!("{word}={value}")),
                None => {
                    return fail(format!(
                        "Environment variable ${word} contains control characters."
                    ))
                }
            },
        }
    }
    let mut manager = Manager::open(o)?;
    if list.is_empty() {
        return Ok(0);
    }
    manager.ask(o);
    match manager.call("SetEnvironment", vec![Value::strings(&list)]) {
        Ok(_) => Ok(0),
        Err(e) => refused("Failed to import environment", &e),
    }
}

pub fn bind(o: &Options, words: &[&str]) -> Did<u8> {
    let name = super::single(o, words[0], "service")?;
    let from = words[1];
    let to = words.get(2).copied().unwrap_or(from);
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    let body = vec![
        (*name).into(),
        from.into(),
        to.into(),
        o.read_only.into(),
        o.mkdir.into(),
    ];
    match manager.call("BindMountUnit", body) {
        Ok(_) => Ok(0),
        Err(e) => refused("Failed to bind mount", &e),
    }
}

pub fn mount_image(o: &Options, words: &[&str]) -> Did<u8> {
    let name = super::single(o, words[0], "service")?;
    let from = words[1];
    let to = words.get(2).copied().unwrap_or(from);
    // PARTITION:OPTIONS for one partition, and options alone for the first one.
    let options = words.get(3).map(|text| {
        let (partition, options) = match text.split_once(':') {
            Some((partition, options)) => (partition, options),
            None => ("root", *text),
        };
        Value::Struct(vec![partition.into(), options.into()])
    });
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    let body = vec![
        (*name).into(),
        from.into(),
        to.into(),
        o.read_only.into(),
        o.mkdir.into(),
        Value::Array("(ss)".into(), options.into_iter().collect()),
    ];
    match manager.call("MountImageUnit", body) {
        Ok(_) => Ok(0),
        Err(e) => refused("Failed to mount image", &e),
    }
}

mod property;

pub fn set_property(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let names = manager.names(o, &words[..1], "service")?;
    let kind = names.first().and_then(|name| name.rsplit('.').next());
    let kind = kind.unwrap_or("service").to_owned();
    let mut properties = Vec::new();
    for word in &words[1..] {
        let Some((name, value)) = word.split_once('=') else {
            return fail(format!("Not an assignment: {}", safe(word)));
        };
        match property::values(&kind, name, value) {
            Ok(found) => properties.extend(
                found
                    .into_iter()
                    .map(|(name, value)| Value::Struct(vec![(*name).into(), value.variant()])),
            ),
            Err(property::Bad::Unknown) => {
                return fail(format!("Unknown assignment: {}", safe(word)))
            }
            Err(property::Bad::Value) => {
                return fail(format!(
                    "Failed to parse {}= value: {}",
                    safe(name),
                    safe(value)
                ))
            }
        }
    }
    manager.ask(o);
    each(&names, |name| {
        let body = vec![
            name.into(),
            o.runtime.into(),
            Value::Array("(sv)".into(), properties.clone()),
        ];
        let done = manager.call("SetUnitProperties", body);
        done.or_else(|e| {
            refused(
                format!("Failed to set unit properties on {}", safe(name)),
                &e,
            )
        })
    })
}

/// The words of a value that is a list.
fn parts(value: &str) -> Vec<String> {
    let words = value.split_whitespace().flat_map(super::list);
    words.collect()
}

#[test]
fn variables_are_written_for_a_shell() {
    for (line, text) in [
        ("A=b", "A=b"),
        ("A=", "A="),
        ("A=a b", "A=$'a b'"),
        ("A=a'b\\", "A=$'a\\'b\\\\'"),
        ("A=\u{e9}", "A=\u{e9}"),
        ("A=\tx\n", "A=$'\\tx\\n'"),
    ] {
        assert_eq!(assignment(line), text);
    }
    assert_eq!(times::span_of("5"), Some(5_000_000));
}
