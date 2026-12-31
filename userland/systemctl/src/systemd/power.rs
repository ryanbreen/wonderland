//! Ending the system or the session, sleeping, and the modes for repair, over
//! org.freedesktop.login1(5) where it runs, and through the targets of the manager.
use super::{
    act, fail,
    manager::{refused, Manager},
    times, Did, Options,
};
use crate::safe;
use bu_dbus::{Bus, Object, Value};
use std::{fs, io::IsTerminal, path::Path};

const LOGIN: Object = Object {
    at: "org.freedesktop.login1",
    path: "/org/freedesktop/login1",
    interface: "org.freedesktop.login1.Manager",
};

/// Flags of the methods with `WithFlags`.
const CHECK_AS_ROOT: u64 = 1;
const KEXEC: u64 = 2;
const SOFT: u64 = 4;
const SOFT_IF_ROOT: u64 = 8;
const SKIP_INHIBITORS: u64 = 16;

/// Whether the kernel is told without any manager, which works in any case.
pub fn forced(o: &Options, verb: &str) -> bool {
    o.force > 1 && ["halt", "poweroff", "reboot"].contains(&verb)
}

/// The method of logind, and the target of the manager.
fn ways(verb: &str) -> (&'static str, &'static str) {
    match verb {
        "halt" => ("Halt", "halt.target"),
        "poweroff" => ("PowerOff", "poweroff.target"),
        "reboot" => ("Reboot", "reboot.target"),
        "kexec" => ("Reboot", "kexec.target"),
        "soft-reboot" => ("Reboot", "soft-reboot.target"),
        "sleep" => ("Sleep", "sleep.target"),
        "suspend" => ("Suspend", "suspend.target"),
        "hibernate" => ("Hibernate", "hibernate.target"),
        "hybrid-sleep" => ("HybridSleep", "hybrid-sleep.target"),
        "suspend-then-hibernate" => ("SuspendThenHibernate", "suspend-then-hibernate.target"),
        "rescue" => ("", "rescue.target"),
        "emergency" => ("", "emergency.target"),
        "exit" => ("", "exit.target"),
        _ => ("", "default.target"),
    }
}

fn is_stop(verb: &str) -> bool {
    ["halt", "poweroff", "reboot", "kexec", "soft-reboot"].contains(&verb)
}

/// Whether a file with a number has another one than 0.
fn set(path: &str) -> bool {
    fs::read_to_string(path).is_ok_and(|text| text.trim() == "1")
}
fn off(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| value == "1")
}

pub fn power(o: &Options, verb: &str, words: &[&str]) -> Did<u8> {
    let sleeps = verb.contains("sleep") || verb == "suspend" || verb.contains("hibernate");
    if o.user && (is_stop(verb) || sleeps) {
        return fail("Bad action for --user mode.");
    }
    if let Some(when) = o.when.as_deref() {
        if is_stop(verb) {
            if verb == "kexec" {
                loaded(o)?;
            }
            return schedule(o, verb, when);
        }
    }
    if verb == "exit" {
        return exit(o, words);
    }
    if verb == "kexec" {
        loaded(o)?;
    }
    if o.dry_run {
        return Ok(0);
    }
    if forced(o, verb) {
        return now(o, verb);
    }
    let argument = words.first().copied().or(o.reboot_argument.as_deref());
    if argument.is_some() && verb != "reboot" {
        return fail("Too many arguments.");
    }
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    if is_stop(verb) || sleeps {
        inhibited(o, &mut manager, verb)?;
    }
    if is_stop(verb) {
        prepare(o, &mut manager, argument)?;
    }
    if o.force > 0 && is_stop(verb) {
        return halfway(&mut manager, verb);
    }
    let (method, target) = ways(verb);
    if method.is_empty() {
        let wait = !o.no_block;
        return act::enter(o, &mut manager, target, "isolate", wait);
    }
    // Without a bus there is no logind, and the manager does it by itself.
    let done = match manager.others() {
        Ok(bus) => ask(o, bus, verb, method),
        Err(_) if bu_sys::user_ids().1 == 0 => Err(bu_dbus::Error::Says(
            "org.freedesktop.DBus.Error.ServiceUnknown".into(),
            String::new(),
        )),
        Err(e) => Err(e),
    };
    let e = match done {
        Ok(()) => return Ok(0),
        Err(e) => e,
    };
    let gone = [
        "ServiceUnknown",
        "UnitMasked",
        "NoSuchUnit",
        "NoReply",
        "NameHasNoOwner",
    ];
    if !gone.contains(&e.name()) && !(sleeps && o.force > 0) {
        return refused(format!("Call to {method} failed"), &e);
    }
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    act::enter(o, &mut manager, target, "replace-irreversibly", false)
}

fn ask(o: &Options, bus: &mut Bus, verb: &str, method: &str) -> bu_dbus::Result<()> {
    bus.interactive = !o.no_ask;
    let mut flags = match o.inhibitors {
        Some(true) => CHECK_AS_ROOT,
        Some(false) => SKIP_INHIBITORS,
        None if o.force > 0 => SKIP_INHIBITORS,
        None => 0,
    };
    match verb {
        "kexec" => flags |= KEXEC,
        "soft-reboot" => flags |= SOFT,
        "reboot" => {
            if set("/sys/kernel/kexec_loaded") && !off("SYSTEMCTL_SKIP_AUTO_KEXEC") {
                flags |= KEXEC;
            }
            if !off("SYSTEMCTL_SKIP_AUTO_SOFT_REBOOT") {
                flags |= SOFT_IF_ROOT;
            }
        }
        "sleep" => return bus.call(LOGIN, "Sleep", vec![flags.into()]).map(|_| ()),
        _ => {}
    }
    let long = format!("{method}WithFlags");
    match bus.call(LOGIN, &long, vec![flags.into()]) {
        // Older ones have only the method without flags.
        Err(e) if e.name() == "UnknownMethod" && flags & (KEXEC | SOFT) == 0 => bus
            .call(LOGIN, method, vec![(!o.no_ask).into()])
            .map(|_| ()),
        other => other.map(|_| ()),
    }
}

/// kexec needs a kernel in memory, and the tool of the distribution puts one there.
fn loaded(o: &Options) -> Did<()> {
    if set("/sys/kernel/kexec_loaded") {
        return Ok(());
    }
    let tool = "/usr/sbin/kexec";
    let why = if Path::new(tool).exists() {
        return if o.force > 0 {
            Ok(())
        } else {
            fail("No kexec kernel is loaded. Load one with 'kexec --load' first.")
        };
    } else {
        "No such file or directory"
    };
    if o.force > 0 {
        return Ok(());
    }
    fail(format!("{tool} is not available: {why}"))
}

/// Tells who does not want the system to stop. Only a person at a terminal is asked to look.
fn inhibited(o: &Options, manager: &mut Manager, verb: &str) -> Did<()> {
    let check = match o.inhibitors {
        Some(check) => check,
        None => std::io::stdin().is_terminal() && o.force == 0,
    };
    if !check || o.when.is_some() {
        return Ok(());
    }
    let Ok(bus) = manager.others() else {
        return Ok(());
    };
    let Ok(found) = bus.call(LOGIN, "ListInhibitors", vec![]) else {
        return Ok(());
    };
    let kind = if is_stop(verb) { "shutdown" } else { "sleep" };
    let mut blocked = false;
    for row in found.first().map(Value::items).unwrap_or_default() {
        let row = row.items();
        let text = |n: usize| row.get(n).and_then(Value::text).unwrap_or_default();
        let number = |n: usize| row.get(n).and_then(Value::number).unwrap_or(0);
        if text(3) != "block" || !text(0).split(':').any(|what| what == kind) {
            continue;
        }
        let user = bu_sys::accounts::Table::Users.name_of(number(4) as u32);
        let user = user.map_or(number(4).to_string(), |name| {
            String::from_utf8_lossy(&name).into_owned()
        });
        let pid = number(5);
        let stat = bu_proc::Proc::new("/").stat(pid as _);
        let program = stat.map_or("n/a".into(), |stat| {
            String::from_utf8_lossy(&stat.comm).into_owned()
        });
        bu_sys::eprintln!(
            "Operation inhibited by \"{}\" (PID {pid} \"{}\", user {}), reason is \"{}\".",
            safe(text(1)),
            safe(&program),
            safe(&user),
            safe(text(2))
        );
        blocked = true;
    }
    if blocked {
        return fail(format!(
            "Please retry operation after closing inhibitors and logging out other users.\n\
             'systemd-inhibit' can be used to list active inhibitors.\n\
             Alternatively, ignore inhibitors and users with 'systemctl {verb} -i'."
        ));
    }
    Ok(())
}

/// What the next start is to do, and what the others at the system are told.
fn prepare(o: &Options, manager: &mut Manager, argument: Option<&str>) -> Did<()> {
    let special = argument.is_some() || o.firmware || o.menu.is_some() || o.entry.is_some();
    if !special && o.message.is_none() && !o.no_wall {
        return Ok(());
    }
    let bus = match manager.others() {
        Ok(bus) => bus,
        Err(_) if !special => return Ok(()),
        Err(e) => return refused("Failed to connect to the bus", &e),
    };
    bus.interactive = !o.no_ask;
    let text = o.message.as_deref().unwrap_or_default();
    let mut calls: Vec<(&str, Vec<Value>, &str)> = Vec::new();
    if let Some(argument) = argument {
        calls.push((
            "SetRebootParameter",
            vec![argument.into()],
            "Failed to set reboot parameter",
        ));
    }
    if o.firmware {
        calls.push((
            "SetRebootToFirmwareSetup",
            vec![true.into()],
            "Cannot indicate to EFI to boot into setup mode",
        ));
    }
    if let Some(time) = o.menu {
        calls.push((
            "SetRebootToBootLoaderMenu",
            vec![time.into()],
            "Cannot indicate to boot loader to enter boot loader entry menu",
        ));
    }
    if let Some(entry) = &o.entry {
        calls.push((
            "SetRebootToBootLoaderEntry",
            vec![(**entry).into()],
            "Cannot set boot into loader entry",
        ));
    }
    for (method, body, what) in calls {
        if let Err(e) = bus.call(LOGIN, method, body) {
            return refused(what, &e);
        }
    }
    let body = vec![text.into(), (!o.no_wall).into()];
    if let Err(e) = bus.call(LOGIN, "SetWallMessage", body) {
        // The system stops all the same.
        bu_sys::eprintln!(
            "Failed to set wall message, ignoring: {}",
            safe(&e.to_string())
        );
    }
    Ok(())
}

/// One --force: the manager stops at once, without stopping the units.
fn halfway(manager: &mut Manager, verb: &str) -> Did<u8> {
    let method = match verb {
        "halt" => "Halt",
        "poweroff" => "PowerOff",
        "kexec" => "KExec",
        "soft-reboot" => "SoftReboot",
        _ => "Reboot",
    };
    let body = if method == "SoftReboot" {
        vec!["".into()]
    } else {
        vec![]
    };
    match manager.call(method, body) {
        Ok(_) => Ok(0),
        // It is gone before it answers.
        Err(bu_dbus::Error::Io(_)) => Ok(0),
        Err(e) => refused("Failed to execute operation", &e),
    }
}

/// Twice --force: the kernel stops, whatever runs.
#[cfg(target_os = "linux")]
fn now(o: &Options, verb: &str) -> Did<u8> {
    use bu_sys::power::Stop;
    if let Err(e) = bu_sys::power::allowed() {
        return fail(format!("Failed to {verb}: {}", bu_sys::errno::reason(&e)));
    }
    bu_sys::eprintln!("{verb}: no unit is stopped first, and what is not written yet is lost.");
    let argument = o.reboot_argument.as_deref().map(std::ffi::CString::new);
    let e = match (verb, &argument) {
        ("halt", _) => bu_sys::power::stop(Stop::Halt),
        ("poweroff", _) => bu_sys::power::stop(Stop::PowerOff),
        (_, Some(Ok(text))) => bu_sys::power::stop(Stop::Tell(text)),
        _ => bu_sys::power::stop(Stop::Restart),
    };
    fail(format!("Failed to {verb}: {}", bu_sys::errno::reason(&e)))
}

#[cfg(not(target_os = "linux"))]
fn now(_: &Options, verb: &str) -> Did<u8> {
    fail(format!("Failed to {verb}: this is no system of systemd's"))
}

fn schedule(o: &Options, verb: &str, when: &str) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    let bus = match manager.others() {
        Ok(bus) => bus,
        Err(e) => return refused("Failed to connect to the bus", &e),
    };
    bus.interactive = !o.no_ask;
    match when {
        "show" => return shown(o, bus),
        "" | "cancel" => {
            return match bus.call(LOGIN, "CancelScheduledShutdown", vec![]) {
                Ok(_) => Ok(0),
                Err(e) => refused("Failed to cancel scheduled shutdown", &e),
            }
        }
        _ => {}
    }
    let time = if when == "auto" {
        u64::MAX
    } else {
        let now = i64::try_from(times::now()).unwrap_or(i64::MAX);
        let time = bu_service::when::parse(when, &crate::zone(), now);
        match time.and_then(|time| u64::try_from(time).ok()) {
            Some(time) => time,
            None => {
                return fail(format!(
                    "Failed to parse --when= argument '{}': Invalid argument",
                    safe(when)
                ))
            }
        }
    };
    if o.dry_run {
        return Ok(0);
    }
    let text = o.message.as_deref().unwrap_or_default();
    if !text.is_empty() || o.no_wall {
        let body = vec![text.into(), (!o.no_wall).into()];
        if let Err(e) = bus.call(LOGIN, "SetWallMessage", body) {
            bu_sys::eprintln!(
                "Failed to set wall message, ignoring: {}",
                safe(&e.to_string())
            );
        }
    }
    let kind = match verb {
        "reboot" if set("/sys/kernel/kexec_loaded") && !off("SYSTEMCTL_SKIP_AUTO_KEXEC") => "kexec",
        other => other,
    };
    match bus.call(LOGIN, "ScheduleShutdown", vec![kind.into(), time.into()]) {
        Ok(_) => shown(o, bus),
        Err(e) => refused("Failed to schedule shutdown", &e),
    }
}

/// Tells for when the end of the system is planned.
fn shown(o: &Options, bus: &mut Bus) -> Did<u8> {
    let planned = match bus.get(LOGIN, "ScheduledShutdown") {
        Ok(planned) => planned,
        Err(e) => return refused("Failed to query scheduled shutdown", &e),
    };
    let kind = planned.items().first().and_then(Value::text);
    let kind = kind.unwrap_or_default();
    if kind.is_empty() {
        return fail("No scheduled shutdown.");
    }
    if o.quiet {
        return Ok(0);
    }
    let name = match kind {
        "reboot" => "Reboot",
        "kexec" => "Reboot via kexec",
        "soft-reboot" => "Soft reboot",
        "halt" => "Halt",
        _ => "Shutdown",
    };
    let time = planned.items().get(1).and_then(Value::number).unwrap_or(0);
    bu_sys::eprintln!(
        "{name} scheduled for {}, use 'systemctl {} --when=cancel' to cancel.",
        o.stamp.show(time),
        safe(kind)
    );
    Ok(0)
}

fn exit(o: &Options, words: &[&str]) -> Did<u8> {
    let code = match words.first() {
        Some(word) => match word.parse::<u8>() {
            Ok(code) => Some(code),
            Err(_) => return fail(format!("Invalid exit code: {}", safe(word))),
        },
        None => None,
    };
    if o.dry_run {
        return Ok(0);
    }
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    if let Some(code) = code {
        if let Err(e) = manager.call("SetExitCode", vec![Value::Byte(code)]) {
            return refused("Failed to set exit code", &e);
        }
    }
    if o.force > 0 {
        return match manager.call("Exit", vec![]) {
            Ok(_) | Err(bu_dbus::Error::Io(_)) => Ok(0),
            Err(e) => refused("Failed to exit", &e),
        };
    }
    act::enter(
        o,
        &mut manager,
        "exit.target",
        "replace-irreversibly",
        false,
    )
}

pub fn switch_root(o: &Options, words: &[&str]) -> Did<u8> {
    if !Path::new("/etc/initrd-release").exists() {
        return fail("Not in initrd, refusing switch-root operation.");
    }
    let root = words.first().copied().filter(|root| !root.is_empty());
    let root = root.unwrap_or("/sysroot");
    if !Path::new(root).is_absolute() || !Path::new(root).is_dir() {
        return fail(format!(
            "Failed to switch root: '{}' is no directory.",
            safe(root)
        ));
    }
    let program = words.get(1).copied().unwrap_or_default();
    if o.dry_run {
        return Ok(0);
    }
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    match manager.call("SwitchRoot", vec![root.into(), program.into()]) {
        Ok(_) | Err(bu_dbus::Error::Io(_)) => Ok(0),
        Err(e) => refused("Failed to switch root", &e),
    }
}
