//! What systemctl changes. Init does it, and init decides who may.
use crate::{named, Named, Options, NAME};
use bu_initctl::Stop;
use bu_service::{ask, Service, System};
use std::{io, time::Duration};

/// How long --no-block waits, which is for init to refuse a request.
const SOON: Duration = Duration::from_millis(200);

/// Why init did not do it.
fn refused(verb: &str, service: &Service, why: &str) -> u8 {
    let unit = service.unit();
    if let Some(rule) = why.strip_prefix("permission denied: ") {
        bu_sys::eprintln!("Failed to {verb} {unit}: Access denied: {rule}.");
        return 1;
    }
    if why.starts_with("no service ") {
        bu_sys::eprintln!(
            "Failed to {verb} {unit}: init runs without it ('systemctl daemon-reload' has it read the table again)."
        );
        return 5;
    }
    if why.contains(" has no reload") {
        bu_sys::eprintln!(
            "Failed to {verb} {unit}: Job type reload is not applicable for unit {unit}."
        );
        return 3;
    }
    if why.starts_with("unknown request ") {
        bu_sys::eprintln!(
            "Failed to {verb} {unit}: this init is older than that request; update Breenix."
        );
        return 1;
    }
    if why.ends_with(bu_service::OVERTAKEN) {
        bu_sys::eprintln!("Job for {unit} canceled.");
        return 1;
    }
    let why = why
        .strip_prefix(&format!("{} did not start: ", service.name))
        .unwrap_or(why);
    bu_sys::eprintln!("Failed to {verb} {unit}: {why}.");
    bu_sys::eprintln!("See 'systemctl status {unit}' and 'journalctl -eu {unit}' for details.");
    1
}

/// Ask init, and say what it did not do.
fn request(options: &Options, verb: &str, word: &str, service: &Service) -> u8 {
    let limit = options.no_block.then_some(SOON);
    match ask(&format!("{word} {}", service.name), limit) {
        Ok(done) => {
            let done = done.unwrap_or_default();
            let mut lines = done.lines();
            let first = lines.next().unwrap_or_default();
            if first.contains(" waits for ") && !options.quiet {
                bu_sys::eprintln!("{NAME}: {first}, and starts then");
            }
            // As that the state in the other commands is an old one.
            lines.for_each(|note| bu_sys::eprintln!("{NAME}: {note}"));
            0
        }
        Err(e) => refused(verb, service, &e.to_string()),
    }
}

pub fn act(options: &Options, system: &System, verb: &str, names: &[&str]) -> io::Result<u8> {
    let mut status = 0;
    let missing = if verb == "stop" { "loaded" } else { "found" };
    for name in named(system, names) {
        let service = match name {
            Named::Found(service) => service,
            Named::Missing(unit) => {
                bu_sys::eprintln!("Failed to {verb} {unit}: Unit {unit} not {missing}.");
                status = 5;
                continue;
            }
        };
        let runs = service.active().active == "active";
        let reloads = service.run.as_ref().and_then(|run| run.reload);
        let word = match verb {
            "start" | "stop" | "restart" => verb,
            "reload" if reloads != Some(false) && !runs => {
                bu_sys::eprintln!("{} is not active, cannot reload.", service.unit());
                status = 1;
                continue;
            }
            "reload" => "reload",
            "try-restart" | "condrestart" if runs => "restart",
            "reload-or-restart" if !runs => "restart",
            _ if !runs => continue,
            _ if reloads == Some(true) => "reload",
            _ => "restart",
        };
        let result = request(options, verb, word, service);
        status = if result == 0 { status } else { result };
    }
    Ok(status)
}

/// Have init read its tables again, and give its answer.
pub fn reload(options: &Options) -> u8 {
    match ask("reload", None) {
        Ok(done) => {
            if let Some(done) = done.filter(|_| !options.quiet) {
                done.lines()
                    .for_each(|line| bu_sys::eprintln!("{NAME}: {line}"));
            }
            0
        }
        Err(e) => {
            bu_sys::eprintln!("Failed to reload daemon: {e}");
            1
        }
    }
}

/// Whether services start with the system. Init writes it down, or this with --root.
pub fn enable(options: &Options, system: &System, enabled: bool, names: &[&str]) -> io::Result<u8> {
    let verb = if enabled { "enable" } else { "disable" };
    let found = named(system, names);
    let missing = found.iter().find_map(|name| match name {
        Named::Missing(unit) => Some(unit.clone()),
        Named::Found(service) => service.definition.is_none().then(|| service.unit()),
    });
    if let Some(unit) = missing {
        bu_sys::eprintln!("Failed to {verb} unit: Unit {unit} does not exist");
        return Ok(1);
    }
    if options.now && options.root.is_some() {
        bu_sys::eprintln!(
            "{NAME}: no --now with --root: init has the services of this system alone"
        );
        return Ok(1);
    }
    let mut status = 0;
    for name in found {
        let Named::Found(service) = name else {
            continue;
        };
        if service.enabled != enabled {
            if options.root.is_some() {
                system.enable(&service.name, enabled)?;
            } else {
                match request(options, verb, verb, service) {
                    0 => {}
                    failed => {
                        status = failed;
                        continue;
                    }
                }
            }
            if !options.quiet {
                let (word, not) = if enabled {
                    ("Enabled", "")
                } else {
                    ("Disabled", "does not ")
                };
                let start = if enabled { "starts" } else { "start" };
                bu_sys::eprintln!(
                    "{word} {}: init {not}{start} it with the system.",
                    service.unit()
                );
            }
        }
        if options.now {
            let word = if enabled { "start" } else { "stop" };
            let result = request(options, word, word, service);
            status = if result == 0 { status } else { result };
        }
    }
    Ok(status)
}

/// Leave this run of the system.
pub fn down(options: &Options, verb: &str) -> io::Result<u8> {
    let stop = match verb {
        "reboot" => Stop::Restart,
        "poweroff" => Stop::PowerOff,
        "halt" => Stop::Halt,
        _ => Stop::Maintenance,
    };
    let result = if options.force && verb != "rescue" {
        force(verb)
    } else {
        stop.ask(None)
    };
    match result {
        Ok(()) => Ok(0),
        Err(e) => {
            bu_sys::eprintln!("Failed to {verb}: {e}");
            Ok(1)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn force(verb: &str) -> io::Result<()> {
    bu_initctl::send(&format!("shutdown {verb} force"))
}

/// The services here are not Breenix's, and main() has ended by now.
#[cfg(target_os = "linux")]
fn force(_: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
