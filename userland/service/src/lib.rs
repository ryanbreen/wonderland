//! service(8): the older words for systemctl(1).
#![forbid(unsafe_code)]
use bu_service::{safe, System};
use std::{ffi::OsString, path::Path, process::ExitCode};

#[cfg(target_os = "linux")]
mod scripts;

const NAME: &str = "service";
const USAGE: &str = "\
Usage: service NAME COMMAND [WORD]...
       service NAME --full-restart
       service --status-all
Control a service of Breenix's init or of systemd, as systemctl(1) does, or run a
script in /etc/init.d.

COMMAND is start, stop, restart, status, reload, force-reload, or try-restart.
A script may know more, and gets every WORD.

      --full-restart  stop the service, and then start it
      --status-all    every service, with + for those that run
  -h, --help
      --version
";
const VERBS: &[&str] = &[
    "start",
    "stop",
    "status",
    "restart",
    "reload",
    "force-reload",
    "try-restart",
];

fn control(verb: &str, name: &str) -> ExitCode {
    control_with(verb, &[], name)
}

fn control_with(verb: &str, more: &[&str], name: &str) -> ExitCode {
    let words = [&["systemctl", verb], more, &["--", name]].concat();
    systemctl::main(words.iter().map(OsString::from))
}

fn all(system: &System) -> ExitCode {
    let mut rows: Vec<_> = system.services.iter().filter(|s| s.run.is_some()).collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    for service in rows {
        let mark = if service.active().active == "active" {
            '+'
        } else {
            '-'
        };
        bu_sys::println!(" [ {mark} ]  {}", safe(&service.name));
    }
    ExitCode::SUCCESS
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = bu_diag::Diagnostics(NAME);
    let args: Vec<_> = argv
        .skip(1)
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    for word in &args {
        match *word {
            "-h" | "--help" => return diag.help(USAGE, 0),
            "--version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    if args.is_empty() {
        bu_sys::eprint!("{USAGE}");
        return ExitCode::FAILURE;
    }
    #[cfg(target_os = "linux")]
    if !bu_service::here() {
        return match &args[..] {
            ["--status-all"] => scripts::all(),
            [name, words @ ..] => scripts::run(name, words),
            [] => ExitCode::FAILURE,
        };
    }
    // Only a script of System V's init would get more words, and there are none here.
    let most = if args[0] == "--status-all" { 1 } else { 2 };
    if let Some(word) = args.get(most) {
        let word = safe(word);
        bu_sys::eprintln!(
            "{NAME}: no use for '{word}': a service takes one command and no options"
        );
        return ExitCode::from(2);
    }
    if !bu_service::here() {
        bu_sys::eprintln!("{}", bu_service::stranger(NAME));
        return ExitCode::FAILURE;
    }
    let system = match System::read(Path::new("/")) {
        Ok(system) => system,
        Err(e) => return bu_sys::finish(NAME, Err(e)),
    };
    let (name, verb) = match &args[..] {
        ["--status-all"] => return all(&system),
        [name, rest @ ..] => (*name, rest.first().copied().unwrap_or_default()),
        [] => return ExitCode::FAILURE,
    };
    // systemctl says that a service is not there, with the status that belongs to the verb.
    let odd = verb != "--full-restart" && !VERBS.contains(&verb);
    if odd && system.find(name).is_none() && !systemctl::has(name) {
        bu_sys::eprintln!("{}: unrecognized service", safe(name));
        return ExitCode::FAILURE;
    }
    match verb {
        "--full-restart" => {
            let stopped = control("stop", name);
            if stopped == ExitCode::SUCCESS {
                control("start", name)
            } else {
                stopped
            }
        }
        // Debian reloads a service that can, and restarts another one.
        "force-reload" => control("reload-or-restart", name),
        verb if VERBS.contains(&verb) => control(verb, name),
        _ => {
            bu_sys::eprintln!("Usage: {NAME} {} {{{}}}.", safe(name), VERBS.join("|"));
            ExitCode::from(2)
        }
    }
}
