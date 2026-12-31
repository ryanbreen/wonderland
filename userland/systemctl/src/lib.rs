//! systemctl(1) for the services of Breenix: the words, the layout, and the statuses of systemd's
//! command, over what init's own control, svc(8), knows and does.
#![forbid(unsafe_code)]
use bu_opt::{Arg, Spec};
use bu_service::{Service, System};
use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::ExitCode,
};

mod act;
mod list;
mod show;
mod status;
mod systemd;
mod timers;

pub use systemd::{all_well, can_reload, has};

const NAME: &str = "systemctl";
const HELP: &str = "\
Usage: systemctl [OPTION]... [COMMAND] [NAME]...
Show and control the services of Breenix's init with the words of systemd.
NAME is a service, as sshd or sshd.service, or a pattern of loaded ones. Quote patterns.

See:
  status [NAME|PID]...     the state, the processes, and the last lines of the log
  show [NAME]...           properties, one to a line
  cat NAME...              the lines of the service in its table
  is-active NAME...        status 0 if one runs, else 3
  is-failed [NAME]...      status 0 if one has failed, else 1
  is-enabled NAME...       status 0 if one starts with the system
  is-system-running        running, or degraded if a service has failed
  list-units [PATTERN]...  the services that init has, as without a command
  list-unit-files [PATTERN]...  the services of the tables
  list-timers              the jobs of cron by their next time

Change:
  start, stop, restart, reload NAME...
  try-restart NAME...      restart what runs
  reload-or-restart, try-reload-or-restart NAME...
  enable, disable, reenable NAME...  start it with the system, or not
  daemon-reload            have init read the tables of services again
  reboot, poweroff, halt, rescue

Options:
  -t, --type=TYPE          only service here; -t help lists the types
      --state=STATE        only units in this state; --failed is --state=failed
  -a, --all                also units that do not run, and empty properties
  -p, --property=NAME      only these properties, and -P NAME only the value
      --value              no names before the values
  -n, --lines=N            lines of the log in status
  -o, --output=FORMAT      how status shows them, as journalctl -o
  -l, --full               do not cut lines
      --plain              no marks in lists
      --no-legend          no headings and no counts; --legend=yes or no
      --timestamp=FORMAT   pretty, utc, or unix
      --now                with enable and disable: also start or stop it
      --no-block           do not wait until it is done
  -f, --force              reboot, poweroff, or halt without stopping the services
      --no-wall, --no-ask-password, --no-reload, --no-warn, -i
                           nothing here sends, asks, reloads, warns, or inhibits
      --root=DIR           read the files below DIR, and enable and disable there
      --image=FILE         the same in a disk image, which only root can mount
  -q, --quiet              fewer messages
      --no-pager           no pager
      --system             the services of the system, the only ones here
  -h, --help
      --version
";

const OPTIONS: &[Spec] = &[
    Spec::new("type", Some('t'), Arg::Required),
    Spec::new("state", None, Arg::Required),
    Spec::new("failed", None, Arg::Flag),
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("property", Some('p'), Arg::Required),
    Spec::short_value("P", 'P'),
    Spec::new("value", None, Arg::Flag),
    Spec::new("lines", Some('n'), Arg::Required),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("full", Some('l'), Arg::Flag),
    Spec::new("plain", None, Arg::Flag),
    Spec::new("legend", None, Arg::Required),
    Spec::new("no-legend", None, Arg::Flag),
    Spec::new("timestamp", None, Arg::Required),
    Spec::new("now", None, Arg::Flag),
    Spec::new("no-block", None, Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("no-wall", None, Arg::Flag),
    Spec::new("no-ask-password", None, Arg::Flag),
    Spec::new("no-reload", None, Arg::Flag),
    Spec::new("no-warn", None, Arg::Flag),
    Spec::short_only("i", 'i'),
    Spec::new("root", None, Arg::Required),
    Spec::new("image", None, Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("no-pager", None, Arg::Flag),
    Spec::new("system", None, Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// Options of systemd's command that have no meaning here, and what to use.
const FOREIGN: &[(Spec, &str)] = &[
    (Spec::new("user", None, Arg::Flag), USER),
    (Spec::new("global", None, Arg::Flag), USER),
    (Spec::new("capsule", Some('C'), Arg::Required), USER),
    (
        Spec::new("host", Some('H'), Arg::Required),
        "use ssh(1) to run it on another machine",
    ),
    (
        Spec::new("machine", Some('M'), Arg::Required),
        "Breenix has no containers",
    ),
    (
        Spec::new("recursive", Some('r'), Arg::Flag),
        "Breenix has no containers",
    ),
    (
        Spec::new("runtime", None, Arg::Flag),
        "init keeps no list that ends with the next start",
    ),
    (
        Spec::new("wait", None, Arg::Flag),
        "init does not tell when a service ends",
    ),
    (
        Spec::new("job-mode", None, Arg::Required),
        "init has no queue of jobs",
    ),
    (
        Spec::new("show-transaction", Some('T'), Arg::Flag),
        "init has no queue of jobs",
    ),
    (Spec::new("kill-whom", None, Arg::Required), KILL),
    (Spec::new("kill-value", None, Arg::Required), KILL),
    (Spec::new("signal", Some('s'), Arg::Required), KILL),
    (Spec::new("reverse", None, Arg::Flag), NEEDS),
    (Spec::new("before", None, Arg::Flag), NEEDS),
    (Spec::new("after", None, Arg::Flag), NEEDS),
    (Spec::new("with-dependencies", None, Arg::Flag), NEEDS),
    (
        Spec::new("dry-run", None, Arg::Flag),
        "init has no rehearsal of a request",
    ),
    (
        Spec::new("when", None, Arg::Required),
        "use shutdown(8), which takes a time",
    ),
    (
        Spec::new("message", None, Arg::Required),
        "use shutdown(8), which sends one",
    ),
    (
        Spec::new("check-inhibitors", None, Arg::Required),
        "nothing here can inhibit it",
    ),
];
const USER: &str = "init has the services of the system and none of a user";
const KILL: &str = "use kill(1) with the PID that 'systemctl show -P MainPID NAME' gives";
const NEEDS: &str = "'systemctl show -p Requires NAME' has what a service needs";

/// Commands of systemd's that have no meaning here, and what to use.
const REFUSED: &[(&str, &str)] = &[
    (
        "mask",
        "use 'systemctl disable --now NAME'; root can still start it by hand",
    ),
    ("unmask", "nothing is masked; use 'systemctl enable NAME'"),
    ("edit", TABLE),
    ("link", TABLE),
    ("revert", TABLE),
    ("set-property", TABLE),
    ("add-wants", TABLE),
    ("add-requires", TABLE),
    (
        "preset",
        "each service starts with the system unless it is disabled; use enable",
    ),
    (
        "preset-all",
        "each service starts with the system unless it is disabled; use enable",
    ),
    ("kill", KILL),
    (
        "reset-failed",
        "a failed service stays so until 'systemctl restart NAME'",
    ),
    ("isolate", LEVEL),
    ("default", LEVEL),
    ("emergency", "use 'systemctl rescue'"),
    ("get-default", LEVEL),
    ("set-default", LEVEL),
    ("list-jobs", "init has no queue of jobs"),
    ("cancel", "init has no queue of jobs"),
    ("list-dependencies", NEEDS),
    (
        "list-sockets",
        "init opens no sockets for services; ss(8) lists those that are open",
    ),
    ("list-paths", "init watches no paths"),
    ("list-automounts", "init mounts nothing on demand"),
    ("list-machines", "Breenix has no containers"),
    ("help", "use man(1)"),
    ("whoami", "use 'systemctl status PID'"),
    (
        "show-environment",
        "init gives services no environment that can be changed",
    ),
    (
        "set-environment",
        "init gives services no environment that can be changed",
    ),
    (
        "unset-environment",
        "init gives services no environment that can be changed",
    ),
    (
        "import-environment",
        "init gives services no environment that can be changed",
    ),
    ("suspend", SLEEP),
    ("hibernate", SLEEP),
    ("hybrid-sleep", SLEEP),
    ("suspend-then-hibernate", SLEEP),
    ("sleep", SLEEP),
    ("kexec", "use 'systemctl reboot'"),
    ("soft-reboot", "use 'systemctl reboot'"),
    ("switch-root", "use 'systemctl reboot'"),
    (
        "daemon-reexec",
        "init runs until the next start of the system; daemon-reload reads the files again",
    ),
    ("exit", "use 'systemctl poweroff'"),
    ("log-level", "init has no levels for its log"),
    ("log-target", "init writes to /var/log/init.log alone"),
    ("service-log-level", "each service sets this for itself"),
    ("service-log-target", "each service sets this for itself"),
    ("service-watchdogs", "init has no watchdogs for services"),
    ("clean", "init keeps no files for services but their logs"),
    ("freeze", KILL),
    ("thaw", KILL),
    ("bind", "services see the files of the system"),
    ("mount-image", "services see the files of the system"),
];
const TABLE: &str =
    "edit /etc/breenix/services, and then use 'systemctl daemon-reload': services(5)";
const LEVEL: &str = "use telinit(8) to change the level, and runlevel(8) to see it";
const SLEEP: &str = "Breenix has no sleep states";

#[derive(Clone, Copy, Default, PartialEq)]
enum Stamp {
    #[default]
    Pretty,
    Utc,
    Unix,
}

#[derive(Default)]
struct Options {
    states: Vec<String>,
    all: bool,
    properties: Vec<String>,
    value: bool,
    lines: Option<usize>,
    format: bu_journal::Format,
    full: bool,
    plain: bool,
    legend: bool,
    stamp: Stamp,
    now: bool,
    no_block: bool,
    force: bool,
    root: Option<PathBuf>,
    quiet: bool,
    pager: bool,
}

impl Options {
    fn root(&self) -> &Path {
        self.root.as_deref().unwrap_or(Path::new("/"))
    }
    fn stamp(&self, ms: u64) -> String {
        let zone = match self.stamp {
            Stamp::Unix => return format!("@{}", ms / 1000),
            Stamp::Utc => bu_time::Zone::utc(),
            Stamp::Pretty => zone(),
        };
        bu_service::stamp(ms, &zone)
    }
}

fn zone() -> bu_time::Zone {
    let set = std::env::var("TZ").ok();
    bu_time::Zone::load(set.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc())
}

const TYPES: &[&str] = &[
    "service",
    "mount",
    "swap",
    "socket",
    "target",
    "device",
    "automount",
    "timer",
    "path",
    "slice",
    "scope",
];

/// Why the command line is refused.
enum Wrong {
    Says(String),
    /// Printed already.
    Said(u8),
}

fn options(args: &[OsString]) -> Result<(Options, Vec<&OsStr>), Wrong> {
    let table: Vec<_> = OPTIONS
        .iter()
        .copied()
        .chain(FOREIGN.iter().map(|(spec, _)| *spec))
        .collect();
    let parsed = bu_opt::getopt_native(&table, args)
        .map_err(|e| Wrong::Says(format!("{NAME}: {}", safe(&e.to_string_lossy()))))?;
    let mut o = Options {
        legend: true,
        pager: true,
        ..Options::default()
    };
    for option in &parsed.options {
        let value = option.value.unwrap_or_default().to_string_lossy();
        let says = |text: String| Err(Wrong::Says(text));
        if let Some((spec, why)) = FOREIGN.iter().find(|(spec, _)| spec.name() == option.name) {
            return says(format!("{NAME}: no --{}: {why}", spec.name()));
        }
        match option.name {
            "help" => {
                return Err(Wrong::Said(told(
                    bu_diag::Diagnostics(NAME).help(HELP.trim_end(), 0),
                )))
            }
            "version" => {
                let version = bu_diag::Diagnostics(NAME).version(env!("CARGO_PKG_VERSION"), 0);
                return Err(Wrong::Said(told(version)));
            }
            "type" if value == "help" => {
                bu_sys::println!("Available unit types:\n{}", TYPES.join("\n"));
                return Err(Wrong::Said(0));
            }
            "type" => {
                for word in value.split(',') {
                    // systemd takes a state here too.
                    let state =
                        ["loaded", "active", "inactive", "failed", "running"].contains(&word);
                    if state {
                        o.states.push(word.into());
                    } else if !TYPES.contains(&word) {
                        let word = safe(word);
                        return says(format!("Unknown unit type or load state '{word}'.\nUse -t help to see a list of allowed values."));
                    } else if word != "service" {
                        return says(format!(
                            "{NAME}: no units of the type {word}: init has only services"
                        ));
                    }
                }
            }
            "state" => o.states.extend(value.split(',').map(str::to_owned)),
            "failed" => o.states.push("failed".into()),
            "all" => o.all = true,
            "property" => o.properties.extend(value.split(',').map(str::to_owned)),
            "P" => {
                o.properties.extend(value.split(',').map(str::to_owned));
                o.value = true;
            }
            "value" => o.value = true,
            "lines" => match value.parse() {
                _ if value == "all" => o.lines = Some(usize::MAX),
                Ok(lines) => o.lines = Some(lines),
                Err(_) => return says(format!("Failed to parse lines '{}'", safe(&value))),
            },
            "output" => o.format = format(&value).map_err(Wrong::Says)?,
            "full" => o.full = true,
            "plain" => o.plain = true,
            "legend" => match &*value {
                "yes" | "true" | "1" | "on" => o.legend = true,
                "no" | "false" | "0" | "off" => o.legend = false,
                _ => {
                    return says(format!(
                        "Failed to parse boolean argument to --legend: {}.",
                        safe(&value)
                    ))
                }
            },
            "no-legend" => o.legend = false,
            "timestamp" => {
                o.stamp = match &*value {
                    "pretty" => Stamp::Pretty,
                    "utc" => Stamp::Utc,
                    "unix" => Stamp::Unix,
                    "us" | "\u{b5}s" | "us+utc" | "\u{b5}s+utc" => {
                        return says(format!(
                            "{NAME}: init gives times in milliseconds; use pretty, utc, or unix"
                        ))
                    }
                    _ => return says(format!("Invalid value: {}.", safe(&value))),
                }
            }
            "now" => o.now = true,
            "no-block" => o.no_block = true,
            "force" => o.force = true,
            "root" => o.root = Some(PathBuf::from(option.value.unwrap_or_default())),
            "quiet" => o.quiet = true,
            "no-pager" => o.pager = false,
            // The image is mounted by now, and --root names it. What others ask for is how it is here.
            _ => {}
        }
    }
    Ok((o, parsed.operands))
}

/// What journalctl -o takes, for the lines of the log in status.
fn format(name: &str) -> Result<bu_journal::Format, String> {
    if let Some((_, why)) = bu_journal::REFUSED.iter().find(|(known, _)| *known == name) {
        return Err(format!("{NAME}: no -o {name}: {why}"));
    }
    let known = bu_journal::FORMATS.iter().find(|(known, _)| *known == name);
    known
        .map(|(_, format)| *format)
        .ok_or(format!("Unknown output '{}'.", safe(name)))
}

/// A word of the user's or of a file, for a message.
fn safe(text: &str) -> String {
    String::from_utf8_lossy(&bu_quote::shown(text.as_bytes(), true)).into_owned()
}

fn told(code: ExitCode) -> u8 {
    u8::from(code != ExitCode::SUCCESS)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut args: Vec<_> = argv.skip(1).collect();
    // It is mounted until this function ends.
    let _image = match bu_image::given(&systemd::table(), &mut args, systemd::writes) {
        Ok(image) => image,
        Err(text) => {
            bu_sys::eprintln!("{text}");
            return ExitCode::FAILURE;
        }
    };
    if systemd::speaks(&args) {
        return ExitCode::from(systemd::main(&args));
    }
    let (options, operands) = match options(&args) {
        Ok(found) => found,
        Err(Wrong::Said(status)) => return ExitCode::from(status),
        Err(Wrong::Says(text)) => {
            bu_sys::eprintln!("{text}");
            return ExitCode::FAILURE;
        }
    };
    match run(&options, &operands) {
        Ok(status) => ExitCode::from(status),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => bu_sys::finish(NAME, Err(e)),
    }
}

/// How many names a command takes.
const NONE: (usize, usize) = (0, 0);
const SOME: (usize, usize) = (1, usize::MAX);
const ANY: (usize, usize) = (0, usize::MAX);

fn run(options: &Options, operands: &[&OsStr]) -> io::Result<u8> {
    let words: Vec<_> = operands.iter().map(|word| word.to_string_lossy()).collect();
    let words: Vec<&str> = words.iter().map(|word| &**word).collect();
    let (verb, names) = words
        .split_first()
        .map_or(("list-units", &[][..]), |(v, n)| (*v, n));
    if let Some((_, why)) = REFUSED.iter().find(|(known, _)| *known == verb) {
        bu_sys::eprintln!("{NAME}: no {verb}: {why}");
        return Ok(1);
    }
    let (least, most) = match verb {
        "start"
        | "stop"
        | "restart"
        | "reload"
        | "try-restart"
        | "condrestart"
        | "reload-or-restart"
        | "try-reload-or-restart"
        | "force-reload"
        | "condreload"
        | "enable"
        | "disable"
        | "reenable"
        | "is-active"
        | "is-enabled"
        | "cat" => SOME,
        "status" | "show" | "is-failed" | "list-units" | "list-unit-files" | "list-timers" => ANY,
        "daemon-reload" | "is-system-running" | "reboot" | "poweroff" | "halt" | "rescue" => NONE,
        _ => {
            bu_sys::eprintln!("Unknown command verb '{}'.", safe(verb));
            return Ok(1);
        }
    };
    if names.len() < least || names.len() > most {
        bu_sys::eprintln!(
            "Too {} arguments.",
            if names.len() < least { "few" } else { "many" }
        );
        return Ok(1);
    }
    if names.contains(&"") {
        bu_sys::eprintln!("{NAME}: a name is empty");
        return Ok(1);
    }
    if options.root.is_none() && !bu_service::here() {
        bu_sys::eprintln!("{}", bu_service::stranger(NAME));
        return Ok(1);
    }
    let system = System::read(options.root())?;
    match verb {
        "list-units" => list::units(options, &system, names),
        "list-unit-files" => list::files(options, &system, names),
        "list-timers" => timers::list(options, &system, names),
        "is-active" | "is-failed" | "is-enabled" => Ok(list::is(options, &system, verb, names)),
        "is-system-running" => {
            let (word, _) = overall(&system);
            if !options.quiet {
                bu_sys::println!("{word}");
            }
            Ok(u8::from(word != "running"))
        }
        "status" => status::status(options, &system, names),
        "show" => show::show(options, &system, names),
        "cat" => list::cat(options, &system, names),
        _ if options.root.is_some() => {
            bu_sys::eprintln!(
                "{NAME}: no {verb} with --root: init has the services of this system alone"
            );
            Ok(1)
        }
        "enable" | "disable" | "reenable" => {
            act::enable(options, &system, verb != "disable", names)
        }
        "daemon-reload" => Ok(act::reload(options)),
        "reboot" | "poweroff" | "halt" | "rescue" => act::down(options, verb),
        _ => act::act(options, &system, verb, names),
    }
}

/// The state of the system, and how many services have failed.
fn overall(system: &System) -> (&'static str, usize) {
    let failed = system
        .services
        .iter()
        .filter(|s| s.active().active == "failed")
        .count();
    let word = match failed {
        _ if !system.running => "offline",
        0 => "running",
        _ => "degraded",
    };
    (word, failed)
}

/// What a name on the command line leads to.
enum Named<'a> {
    Found(&'a Service),
    /// The unit that nobody has.
    Missing(String),
}

/// The services of names and patterns. A pattern means what init has, and may match nothing.
fn named<'a>(system: &'a System, words: &[&str]) -> Vec<Named<'a>> {
    let mut found = Vec::new();
    for word in words {
        if word.contains(['*', '?', '[']) {
            let loaded = system
                .services
                .iter()
                .filter(|s| s.run.is_some() && matches(word, s));
            found.extend(loaded.map(Named::Found));
        } else {
            let service = system.find(word).map(Named::Found);
            found.push(service.unwrap_or_else(|| Named::Missing(unit(word))));
        }
    }
    found
}

/// The name of the unit that a word means.
fn unit(word: &str) -> String {
    let typed = TYPES.iter().any(|kind| {
        word.strip_suffix(kind)
            .is_some_and(|rest| rest.ends_with('.'))
    });
    safe(word) + if typed { "" } else { ".service" }
}

fn matches(pattern: &str, service: &Service) -> bool {
    let pattern = bu_glob::Pattern::plain(pattern.as_bytes(), bu_glob::Charset::Utf8);
    pattern.matches(service.unit().as_bytes())
}

#[cfg(test)]
mod tests;
