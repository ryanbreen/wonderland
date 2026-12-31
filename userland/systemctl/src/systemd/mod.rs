//! systemctl for the systemd of a Linux system: over D-Bus where its service manager runs, by
//! org.freedesktop.systemd1(5), and with the unit files alone where it does not. On Breenix, init
//! is the service manager, and takes requests on a socket of its own.
use crate::{safe, NAME};
use bu_dbus::Place as At;
use bu_opt::{Arg, Spec};
use bu_unit::Scope;
use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

mod act;
mod edit;
mod files;
pub mod help;
mod init;
mod lists;
mod log;
mod manager;
mod other;
mod power;
mod show;
mod status;
mod times;
mod tree;

use times::Stamp;

/// The options that only systemd has a use for. The others are in `OPTIONS`.
pub const MORE: &[Spec] = &[
    Spec::new("user", None, Arg::Flag),
    Spec::new("global", None, Arg::Flag),
    Spec::new("capsule", Some('C'), Arg::Required),
    Spec::new("host", Some('H'), Arg::Required),
    Spec::new("machine", Some('M'), Arg::Required),
    Spec::new("recursive", Some('r'), Arg::Flag),
    Spec::new("image", None, Arg::Required),
    Spec::new("image-policy", None, Arg::Required),
    Spec::new("runtime", None, Arg::Flag),
    Spec::new("wait", None, Arg::Flag),
    Spec::new("job-mode", None, Arg::Required),
    Spec::new("fail", None, Arg::Flag),
    Spec::new("show-transaction", Some('T'), Arg::Flag),
    Spec::new("kill-whom", None, Arg::Required),
    Spec::new("kill-value", None, Arg::Required),
    Spec::new("signal", Some('s'), Arg::Required),
    Spec::new("what", None, Arg::Required),
    Spec::new("reverse", None, Arg::Flag),
    Spec::new("before", None, Arg::Flag),
    Spec::new("after", None, Arg::Flag),
    Spec::new("with-dependencies", None, Arg::Flag),
    Spec::new("show-types", None, Arg::Flag),
    Spec::new("dry-run", None, Arg::Flag),
    Spec::new("when", None, Arg::Required),
    Spec::new("message", None, Arg::Required),
    Spec::new("check-inhibitors", None, Arg::Required),
    Spec::new("preset-mode", None, Arg::Required),
    Spec::new("reboot-argument", None, Arg::Required),
    Spec::new("firmware-setup", None, Arg::Flag),
    Spec::new("boot-loader-menu", None, Arg::Required),
    Spec::new("boot-loader-entry", None, Arg::Required),
    Spec::new("mkdir", None, Arg::Flag),
    Spec::new("read-only", None, Arg::Flag),
    Spec::new("marked", None, Arg::Flag),
    Spec::new("drop-in", None, Arg::Required),
    Spec::new("stdin", None, Arg::Flag),
];

/// The system that a command works on.
#[derive(Clone, Debug, Default, PartialEq)]
enum Machine {
    /// The one that this runs in, or its files if no systemd runs there.
    #[default]
    This,
    /// Another one, or a part of this one, with a bus of its own: --host, --machine, and --capsule.
    Far(At),
    /// The files below another root alone: --root.
    Root(PathBuf),
}

/// Where a command acts. It is decided once, before anything is done, and every verb asks this.
#[derive(Clone, Debug, Default)]
struct Place {
    machine: Machine,
    /// Whose units: those of the system, of this user, or of all users.
    scope: Scope,
}

impl Options {
    /// What the lists call the system, if it is not this one.
    fn host(&self) -> Option<&str> {
        match &self.place.machine {
            Machine::Far(At::Host(name) | At::Capsule(name)) => Some(name),
            Machine::Far(At::Machine(name)) => {
                bu_dbus::place::machine(name).and_then(|(_, name)| name)
            }
            _ => None,
        }
    }
    /// Whether the files and the processes are those of another system, and not of this one.
    fn far(&self) -> bool {
        self.host().is_some() && !self.capsule()
    }
    fn capsule(&self) -> bool {
        matches!(self.place.machine, Machine::Far(At::Capsule(_)))
    }
    /// The root with the files that are worked on, if it is not the one of this system.
    fn root(&self) -> Option<&Path> {
        match &self.place.machine {
            Machine::Root(root) => Some(root),
            _ => None,
        }
    }
    /// Whether this is about the system that runs here. Its kernel, its processes, and its
    /// environment say nothing about another one.
    fn here(&self) -> bool {
        self.place.machine == Machine::This
    }
    /// Whether Breenix's init is the service manager, and takes unit files.
    fn breenix(&self) -> bool {
        self.here() && init::here()
    }
    fn user(&self) -> bool {
        self.place.scope == Scope::User
    }
    fn global(&self) -> bool {
        self.place.scope == Scope::Global
    }
    /// Whether the files are worked on by this program, and not by a service manager.
    fn direct(&self) -> bool {
        match self.place.machine {
            Machine::Root(_) => true,
            Machine::Far(_) => false,
            Machine::This => {
                let wanted = std::env::var("SYSTEMCTL_INSTALL_CLIENT_SIDE").is_ok_and(|v| v == "1");
                self.global() || wanted || offline() || (!self.user() && !booted())
            }
        }
    }

    /// Refuses what Breenix's init has nothing for, and tells what to use.
    fn known(&self, verb: &str) -> Did<()> {
        const USER: &str = "init has the services of the system and none of a user";
        const LOADER: &str = "init tells the boot loader nothing";
        let options = [
            (self.user(), "user", USER),
            (self.global(), "global", USER),
            (
                self.transaction,
                "show-transaction",
                "init tells how the job of each NAME ended, and of no others",
            ),
            (
                self.kill_value.is_some(),
                "kill-value",
                "init sends a signal without a value",
            ),
            (self.marked, "marked", "init has no marks on units"),
            (
                self.when.is_some(),
                "when",
                "use shutdown(8), which takes a time",
            ),
            (
                self.message.is_some(),
                "message",
                "use shutdown(8), which sends one",
            ),
            (self.reboot_argument.is_some(), "reboot-argument", LOADER),
            (self.firmware, "firmware-setup", LOADER),
            (self.menu.is_some(), "boot-loader-menu", LOADER),
            (self.entry.is_some(), "boot-loader-entry", LOADER),
        ];
        if let Some((_, option, why)) = options.iter().find(|(given, ..)| *given) {
            return fail(format!("{NAME}: no --{option}: {why}"));
        }
        const EDIT: &str = "use 'systemctl edit NAME', and then restart it";
        const OTHER: &[(&str, &str)] = &[
            ("set-property", EDIT),
            ("bind", EDIT),
            ("mount-image", EDIT),
            ("freeze", "use 'systemctl kill -s STOP NAME'"),
            ("thaw", "use 'systemctl kill -s CONT NAME'"),
            (
                "clean",
                "init keeps no files for units but their logs in /var/log",
            ),
            (
                "show-environment",
                "units have the variables that their files name",
            ),
            (
                "set-environment",
                "use Environment= in the file of the unit",
            ),
            (
                "unset-environment",
                "use UnsetEnvironment= in the file of the unit",
            ),
            (
                "import-environment",
                "use Environment= in the file of the unit",
            ),
            (
                "daemon-reexec",
                "init runs until the next start of the system; daemon-reload reads the files again",
            ),
            (
                "service-watchdogs",
                "use WatchdogSec= in the file of the unit",
            ),
        ];
        const SAME: [&str; 13] = [
            "suspend",
            "hibernate",
            "hybrid-sleep",
            "suspend-then-hibernate",
            "sleep",
            "kexec",
            "soft-reboot",
            "switch-root",
            "exit",
            "log-level",
            "log-target",
            "service-log-level",
            "service-log-target",
        ];
        let same = crate::REFUSED
            .iter()
            .filter(|(known, _)| SAME.contains(known));
        match OTHER.iter().chain(same).find(|(known, _)| *known == verb) {
            Some((_, why)) => fail(format!("{NAME}: no {verb}: {why}")),
            None => Ok(()),
        }
    }

    /// The same options for what is shown of init's table.
    fn table(&self) -> Did<crate::Options> {
        let format = match &*self.output {
            "" => Ok(bu_journal::Format::default()),
            name => crate::format(name),
        };
        Ok(crate::Options {
            states: self.states.clone(),
            all: self.all,
            lines: self.lines,
            format: format.or_else(fail)?,
            full: self.full,
            plain: self.plain,
            stamp: match self.stamp {
                Stamp::Unix => crate::Stamp::Unix,
                Stamp::Utc | Stamp::MicroUtc => crate::Stamp::Utc,
                Stamp::Pretty | Stamp::Micro => crate::Stamp::Pretty,
            },
            force: self.force > 0,
            quiet: self.quiet,
            pager: self.pager,
            ..crate::Options::default()
        })
    }

    /// Refuses what a verb cannot do at this place.
    fn allow(&self, verb: &str, on: On, words: &[&str]) -> Did<()> {
        let far = self.far();
        let host = matches!(self.place.machine, Machine::Far(At::Host(_)));
        if far && self.global() || host && self.user() {
            return fail("Cannot access user instance remotely.");
        }
        if self.root().is_some() && on == Bus {
            return fail(format!(
                "Verb '{verb}' cannot be used with --root= or --image=."
            ));
        }
        if self.global() && (on == Bus && verb != "edit" || verb == "is-system-running") {
            return fail("--global is not supported for this operation.");
        }
        match verb {
            "edit" if far => fail("Cannot edit units remotely."),
            "cat" if far => fail("Cannot remotely cat units."),
            "switch-root" if far => fail("Cannot switch root remotely."),
            "whoami" if far && words.is_empty() => {
                fail("With --host, whoami needs the PID of a process on that machine.")
            }
            _ if far && power::forced(self, verb) => {
                fail("With --host, --force can be given only once: a kernel is told to stop only by a program on its own machine.")
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Default)]
pub struct Options {
    place: Place,
    types: Vec<String>,
    states: Vec<String>,
    all: bool,
    properties: Vec<String>,
    value: bool,
    lines: Option<usize>,
    output: String,
    full: bool,
    plain: bool,
    legend: Option<bool>,
    stamp: Stamp,
    recursive: bool,
    now: bool,
    no_block: bool,
    wait: bool,
    force: u8,
    no_wall: bool,
    no_ask: bool,
    no_reload: bool,
    no_warn: bool,
    quiet: bool,
    pager: bool,
    runtime: bool,
    mode: Option<String>,
    fail: bool,
    transaction: bool,
    whom: Option<String>,
    kill_value: Option<i32>,
    signal: Option<i32>,
    what: Vec<String>,
    reverse: bool,
    before: bool,
    after: bool,
    with_dependencies: bool,
    show_types: bool,
    dry_run: bool,
    when: Option<String>,
    message: Option<String>,
    inhibitors: Option<bool>,
    preset: bu_unit::Mode,
    reboot_argument: Option<String>,
    firmware: bool,
    menu: Option<u64>,
    entry: Option<String>,
    mkdir: bool,
    read_only: bool,
    marked: bool,
    drop_in: Option<String>,
    stdin: bool,
}

/// A thing done, or the status with which the command ends. Its reason is printed by then.
pub type Did<T> = Result<T, u8>;

/// Prints why a thing is not done.
fn fail<T>(text: impl AsRef<str>) -> Did<T> {
    bu_sys::eprintln!("{}", text.as_ref());
    Err(1)
}

/// The words of a list, each once and with its commas gone.
fn list(value: &str) -> impl Iterator<Item = String> + '_ {
    value
        .split(',')
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
}

/// An option whose list may not be empty.
fn some(option: &str, value: &str) -> Did<()> {
    if value.is_empty() {
        return fail(format!("--{option}= requires arguments."));
    }
    Ok(())
}

fn bool_of(value: &str) -> Option<bool> {
    match value {
        "yes" | "true" | "1" | "on" | "y" | "t" => Some(true),
        "no" | "false" | "0" | "off" | "n" | "f" => Some(false),
        _ => None,
    }
}

fn truth(option: &str, value: &str) -> Did<bool> {
    bool_of(value).map_or_else(
        || {
            fail(format!(
                "Failed to parse boolean argument to --{option}: {}.",
                safe(value)
            ))
        },
        Ok,
    )
}

const RESOURCES: &[&str] = &[
    "runtime",
    "state",
    "cache",
    "logs",
    "configuration",
    "fdstore",
];
const FORMATS: &[&str] = &[
    "short",
    "short-full",
    "short-iso",
    "short-iso-precise",
    "short-precise",
    "short-monotonic",
    "short-delta",
    "short-unix",
    "verbose",
    "export",
    "json",
    "json-pretty",
    "json-sse",
    "json-seq",
    "cat",
    "with-unit",
];

/// The options, and the words that are none.
fn parse(args: &[OsString]) -> Did<(Options, Vec<String>)> {
    let table: Vec<_> = crate::OPTIONS.iter().chain(MORE).copied().collect();
    let parsed = match bu_opt::getopt_native(&table, args) {
        Ok(parsed) => parsed,
        Err(e) => return fail(format!("{NAME}: {}", safe(&e.to_string_lossy()))),
    };
    let mut o = Options {
        pager: true,
        ..Options::default()
    };
    let (mut far, mut root) = (None, None);
    for option in &parsed.options {
        let value = option.value.unwrap_or_default().to_string_lossy();
        let value = &*value;
        let own = || Some(value.to_owned());
        match option.name {
            "help" => {
                let told = bu_diag::Diagnostics(NAME).help(help::HELP.trim_end(), 0);
                return Err(crate::told(told));
            }
            "version" => {
                let version = bu_diag::Diagnostics(NAME).version(env!("CARGO_PKG_VERSION"), 0);
                return Err(crate::told(version));
            }
            "type" => {
                some("type", value)?;
                for word in list(value) {
                    if word == "help" {
                        bu_sys::println!("Available unit types:\n{}", crate::TYPES.join("\n"));
                        return Err(0);
                    }
                    if crate::TYPES.contains(&&*word) {
                        o.types.push(word);
                    } else if lists::LOADS.contains(&&*word) {
                        o.states.push(word);
                    } else {
                        return fail(format!(
                            "Unknown unit type or load state '{}'.\nUse -t help to see a list of allowed values.",
                            safe(&word)
                        ));
                    }
                }
            }
            "state" => {
                some("state", value)?;
                if list(value).any(|word| word == "help") {
                    lists::states();
                    return Err(0);
                }
                o.states.extend(list(value));
            }
            "failed" => o.states.push("failed".into()),
            "all" => o.all = true,
            "property" | "P" => {
                o.properties.extend(list(value));
                o.value |= option.name == "P";
                if value.is_empty() {
                    o.all = true;
                }
            }
            "value" => o.value = true,
            "lines" => match value.parse() {
                _ if value == "all" => o.lines = Some(usize::MAX),
                Ok(lines) => o.lines = Some(lines),
                Err(_) => return fail(format!("Failed to parse lines '{}'", safe(value))),
            },
            "output" if value == "help" => {
                bu_sys::println!("{}", FORMATS.join("\n"));
                return Err(0);
            }
            "output" if FORMATS.contains(&value) => o.output = value.into(),
            "output" => return fail(format!("Unknown output '{}'.", safe(value))),
            "full" => o.full = true,
            "plain" => o.plain = true,
            "legend" => o.legend = Some(truth("legend", value)?),
            "no-legend" => o.legend = Some(false),
            "timestamp" if value == "help" => {
                bu_sys::println!("pretty\nus\nutc\nus+utc\nunix");
                return Err(0);
            }
            "timestamp" => match Stamp::parse(value) {
                Some(stamp) => o.stamp = stamp,
                None => return fail(format!("Invalid value: {}.", safe(value))),
            },
            "now" => o.now = true,
            "no-block" => o.no_block = true,
            "wait" => o.wait = true,
            "force" => o.force = o.force.saturating_add(1),
            "no-wall" => o.no_wall = true,
            "no-ask-password" => o.no_ask = true,
            "no-reload" => o.no_reload = true,
            "no-warn" => o.no_warn = true,
            "i" => o.inhibitors = Some(false),
            "check-inhibitors" => {
                o.inhibitors = match (value, bool_of(value)) {
                    ("auto", _) => None,
                    (_, Some(wanted)) => Some(wanted),
                    _ => {
                        return fail(format!(
                            "Failed to parse --check-inhibitors= argument: {}",
                            safe(value)
                        ))
                    }
                }
            }
            "root" => root = option.value.map(PathBuf::from),
            "quiet" => o.quiet = true,
            "no-pager" => o.pager = false,
            "user" => o.place.scope = Scope::User,
            "system" => o.place.scope = Scope::System,
            "global" => o.place.scope = Scope::Global,
            "host" => far = own().map(At::Host),
            "machine" => far = own().map(At::Machine),
            "capsule" if !bu_dbus::place::valid(value) => {
                return fail(format!("Invalid capsule name: {}", safe(value)))
            }
            "capsule" => {
                far = own().map(At::Capsule);
                o.place.scope = Scope::User;
            }
            "recursive" => o.recursive = true,
            "image" | "image-policy" => {
                return fail(format!(
                    "{NAME}: no --{}: mount the image, and use --root",
                    option.name
                ))
            }
            "runtime" => o.runtime = true,
            "job-mode" => o.mode = own(),
            "fail" => {
                o.mode = Some("fail".into());
                o.fail = true;
            }
            "show-transaction" => o.transaction = true,
            "kill-whom" => o.whom = own(),
            "kill-value" => match other::number(value) {
                Some(number) => o.kill_value = Some(number),
                None => {
                    return fail(format!(
                        "Unable to parse signal queue value: {}",
                        safe(value)
                    ))
                }
            },
            "signal" => o.signal = Some(other::signal(value)?),
            "what" => {
                for word in list(value) {
                    if word == "help" {
                        bu_sys::println!("{}\nall", RESOURCES.join("\n"));
                        return Err(0);
                    }
                    if word == "all" {
                        o.what = RESOURCES.iter().map(|&word| word.into()).collect();
                    } else {
                        o.what.push(word);
                    }
                }
            }
            "reverse" => o.reverse = true,
            "before" => o.before = true,
            "after" => o.after = true,
            "with-dependencies" => o.with_dependencies = true,
            "show-types" => o.show_types = true,
            "dry-run" => o.dry_run = true,
            "when" => o.when = own(),
            "message" => o.message = own(),
            "preset-mode" => {
                o.preset = match value {
                    "full" => bu_unit::Mode::Full,
                    "enable-only" => bu_unit::Mode::EnableOnly,
                    "disable-only" => bu_unit::Mode::DisableOnly,
                    "help" => {
                        bu_sys::println!("full\nenable-only\ndisable-only");
                        return Err(0);
                    }
                    _ => return fail(format!("Failed to parse preset mode: {}.", safe(value))),
                }
            }
            "reboot-argument" => o.reboot_argument = own(),
            "firmware-setup" => o.firmware = true,
            "boot-loader-menu" => match times::span_of(value) {
                Some(us) => o.menu = Some(us),
                None => {
                    return fail(format!(
                        "Failed to parse --boot-loader-menu= argument '{}'.",
                        safe(value)
                    ))
                }
            },
            "boot-loader-entry" => o.entry = own(),
            "mkdir" => o.mkdir = true,
            "read-only" => o.read_only = true,
            "marked" => o.marked = true,
            "drop-in" => o.drop_in = own(),
            "stdin" => o.stdin = true,
            _ => {}
        }
    }
    let root = root.filter(|root| !root.as_os_str().is_empty());
    let here = |far: &At| match far {
        At::Machine(name) => bu_dbus::place::machine(name) == Some((None, None)),
        _ => false,
    };
    o.place.machine = match (far.filter(|far| !here(far)), root) {
        (Some(_), Some(_)) => {
            return fail("--host=, --machine=, --capsule=, and --root= name two systems, and a command works on one.")
        }
        (Some(At::Capsule(_)), None) if o.place.scope != Scope::User => {
            return fail("Cannot access system instance with --capsule=/-C.")
        }
        (Some(far), None) => Machine::Far(far),
        (None, Some(root)) => Machine::Root(root),
        (None, None) => Machine::This,
    };
    if o.no_block && o.wait {
        return fail("--wait may not be combined with --no-block.");
    }
    let words = parsed.operands.iter();
    let words = words.map(|word| word.to_string_lossy().into_owned());
    Ok((o, words.collect()))
}

/// What a verb works on.
#[derive(Clone, Copy, PartialEq)]
enum On {
    /// The service manager.
    Bus,
    /// Unit files, of a system that need not run.
    Files,
}
use On::{Bus, Files};

/// The verbs, how many words each takes, and what it works on.
const VERBS: &[(&str, usize, usize, On)] = &[
    ("list-units", 0, MANY, Bus),
    ("list-unit-files", 0, MANY, Files),
    ("list-automounts", 0, MANY, Bus),
    ("list-paths", 0, MANY, Bus),
    ("list-sockets", 0, MANY, Bus),
    ("list-timers", 0, MANY, Bus),
    ("list-jobs", 0, MANY, Bus),
    ("list-machines", 0, MANY, Bus),
    ("cancel", 0, MANY, Bus),
    ("start", 1, MANY, Bus),
    ("stop", 1, MANY, Bus),
    ("reload", 1, MANY, Bus),
    ("restart", 1, MANY, Bus),
    ("try-restart", 1, MANY, Bus),
    ("reload-or-restart", 0, MANY, Bus),
    ("reload-or-try-restart", 1, MANY, Bus),
    ("try-reload-or-restart", 1, MANY, Bus),
    ("force-reload", 1, MANY, Bus),
    ("condreload", 1, MANY, Bus),
    ("condrestart", 1, MANY, Bus),
    ("isolate", 1, 1, Bus),
    ("kill", 1, MANY, Bus),
    ("clean", 1, MANY, Bus),
    ("freeze", 1, MANY, Bus),
    ("thaw", 1, MANY, Bus),
    ("is-active", 1, MANY, Bus),
    ("is-failed", 0, MANY, Bus),
    ("show", 0, MANY, Bus),
    ("cat", 1, MANY, Bus),
    ("status", 0, MANY, Bus),
    ("help", 1, MANY, Bus),
    ("daemon-reload", 0, 0, Bus),
    ("daemon-reexec", 0, 0, Bus),
    ("log-level", 0, 1, Bus),
    ("log-target", 0, 1, Bus),
    ("service-log-level", 1, 2, Bus),
    ("service-log-target", 1, 2, Bus),
    ("service-watchdogs", 0, 1, Bus),
    ("show-environment", 0, 0, Bus),
    ("set-environment", 1, MANY, Bus),
    ("unset-environment", 1, MANY, Bus),
    ("import-environment", 0, MANY, Bus),
    ("halt", 0, 0, Bus),
    ("poweroff", 0, 0, Bus),
    ("reboot", 0, 1, Bus),
    ("kexec", 0, 0, Bus),
    ("soft-reboot", 0, 0, Bus),
    ("sleep", 0, 0, Bus),
    ("suspend", 0, 0, Bus),
    ("hibernate", 0, 0, Bus),
    ("hybrid-sleep", 0, 0, Bus),
    ("suspend-then-hibernate", 0, 0, Bus),
    ("default", 0, 0, Bus),
    ("rescue", 0, 0, Bus),
    ("emergency", 0, 0, Bus),
    ("exit", 0, 1, Bus),
    ("reset-failed", 0, MANY, Bus),
    ("enable", 1, MANY, Files),
    ("disable", 1, MANY, Files),
    ("is-enabled", 1, MANY, Files),
    ("reenable", 1, MANY, Files),
    ("preset", 1, MANY, Files),
    ("preset-all", 0, 0, Files),
    ("mask", 1, MANY, Files),
    ("unmask", 1, MANY, Files),
    ("link", 1, MANY, Files),
    ("revert", 1, MANY, Files),
    ("switch-root", 0, 2, Bus),
    ("list-dependencies", 0, MANY, Bus),
    ("set-default", 1, 1, Files),
    ("get-default", 0, 0, Files),
    ("set-property", 2, MANY, Bus),
    ("is-system-running", 0, 0, Files),
    ("add-wants", 2, MANY, Files),
    ("add-requires", 2, MANY, Files),
    ("edit", 1, MANY, Bus),
    ("bind", 2, 3, Bus),
    ("mount-image", 3, 4, Bus),
    ("whoami", 0, MANY, Bus),
];
const MANY: usize = usize::MAX;

/// Whether this command speaks for systemd: on Linux, and for the files below another root that
/// has no table of Breenix's init. An option that is wrong is told later.
pub fn speaks(args: &[OsString]) -> bool {
    let table: Vec<_> = crate::OPTIONS.iter().chain(MORE).copied().collect();
    let parsed = bu_opt::getopt_native(&table, args).ok();
    let root = parsed.as_ref().and_then(|parsed| {
        let mut roots = parsed.options.iter().rev().filter(|o| o.name == "root");
        roots.next().and_then(|root| root.value).map(PathBuf::from)
    });
    match root.filter(|root| !root.as_os_str().is_empty()) {
        Some(root) if root.join("etc/breenix/services").exists() => {
            parsed.is_some_and(|parsed| about_files(&root, &parsed.operands))
        }
        Some(_) => true,
        None => init::here() || cfg!(target_os = "linux") && !bu_service::here(),
    }
}

/// Whether a command for the files of a Breenix below another root means unit files, and not the
/// services of the table there, which goes before a file of the same name.
fn about_files(root: &Path, operands: &[&OsStr]) -> bool {
    let words: Vec<_> = operands.iter().map(|word| word.to_string_lossy()).collect();
    let Some((verb, names)) = words.split_first() else {
        return false;
    };
    let old = [
        "enable",
        "disable",
        "reenable",
        "is-enabled",
        "list-unit-files",
    ];
    let files = VERBS
        .iter()
        .any(|(known, _, _, on)| known == verb && *on == Files);
    if !files || &**verb == "is-system-running" {
        return false;
    }
    let units = bu_unit::Units::new(Some(root), Scope::System).ok();
    let table = bu_service::System::read(root).ok();
    let has = |word: &str| {
        if table
            .as_ref()
            .is_some_and(|table| table.find(word).is_some())
        {
            return false;
        }
        let name = bu_unit::Name::new(&bu_unit::meant(word, "service").name);
        name.zip(units.as_ref())
            .is_some_and(|(name, units)| units.has(&name).unwrap_or(true))
    };
    !old.contains(&&**verb) || names.iter().any(|name| has(name))
}

/// Whether there is a service manager for unit files: Breenix's init, or systemd by sd_booted(3).
fn booted() -> bool {
    init::here() || std::fs::symlink_metadata("/run/systemd/system").is_ok_and(|data| data.is_dir())
}

/// Whether what runs here is not the system that the files belong to, as in a chroot.
fn offline() -> bool {
    use std::os::unix::fs::MetadataExt;
    if let Ok(set) = std::env::var("SYSTEMD_OFFLINE") {
        if let "1" | "yes" | "true" | "on" = &*set {
            return true;
        }
        if let "0" | "no" | "false" | "off" = &*set {
            return false;
        }
    }
    let own = std::fs::metadata("/").map(|data| (data.dev(), data.ino()));
    let first = std::fs::metadata("/proc/1/root").map(|data| (data.dev(), data.ino()));
    matches!((own, first), (Ok(own), Ok(first)) if own != first)
}

pub fn main(args: &[OsString]) -> u8 {
    let done = parse(args).and_then(|(options, words)| run(&options, &words));
    done.unwrap_or_else(|status| status)
}

/// Whether a unit can take its settings again without a restart. False where nobody can tell.
pub fn can_reload(unit: &str) -> bool {
    let Ok(mut manager) = manager::Manager::open(&Options::default()) else {
        return false;
    };
    let unit = bu_unit::meant(unit, "service").name;
    let can = manager.ask_unit(&unit, "CanReload").ok();
    can.and_then(|can| can.truth()) == Some(true)
}

/// Whether Breenix's init has a unit file or a service with this name.
pub fn has(name: &str) -> bool {
    let unit = bu_unit::meant(name, "service").name;
    init::here() && init::of(&unit).is_ok_and(|said| said.get("LoadState") == "loaded")
}

/// Whether the system has started, and nothing in it has failed.
pub fn all_well() -> bool {
    let state = manager::Manager::open(&Options::default())
        .ok()
        .and_then(|mut manager| manager.property("SystemState").ok());
    state.is_some_and(|state| state.text() == Some("running"))
}

fn run(o: &Options, words: &[String]) -> Did<u8> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (verb, words) = words
        .split_first()
        .map_or(("list-units", &[][..]), |(v, n)| (*v, n));
    let Some((_, least, most, on)) = VERBS.iter().find(|(known, ..)| *known == verb) else {
        let near = VERBS
            .iter()
            .map(|(known, ..)| (distance(verb, known), known))
            .filter(|(far, known)| *far <= 5 && *far < known.len().max(verb.len()));
        let begun = VERBS.iter().find(|(known, ..)| known.starts_with(verb));
        let begun = begun.map(|(known, ..)| (0, known));
        let hint = begun.or_else(|| near.min_by_key(|(far, _)| *far));
        let hint = hint.map_or(String::new(), |(_, known)| {
            format!(", did you mean '{known}'?")
        });
        let end = if hint.is_empty() { "." } else { "" };
        return fail(format!("Unknown command verb '{}'{hint}{end}", safe(verb)));
    };
    if words.len() < *least {
        return fail("Too few arguments.");
    }
    if words.len() > *most {
        return fail("Too many arguments.");
    }
    if o.breenix() {
        o.known(verb)?;
    }
    o.allow(verb, *on, words)?;
    if *on == Files {
        return files::run(o, verb, words);
    }
    if o.here() && offline() && !power::forced(o, verb) {
        if !o.quiet {
            bu_sys::eprintln!("Running in chroot, ignoring command '{verb}'");
        }
        return Ok(0);
    }
    match verb {
        "list-units" => lists::units(o, words),
        "list-automounts" => lists::automounts(o, words),
        "list-paths" => lists::paths(o, words),
        "list-sockets" => lists::sockets(o, words),
        "list-timers" => lists::timers(o, words),
        "list-jobs" => lists::jobs(o, words),
        "list-machines" => lists::machines(o, words),
        "list-dependencies" => tree::dependencies(o, words),
        "is-active" => lists::is(o, words, &["active", "reloading", "refreshing"], 3),
        "is-failed" if words.is_empty() => lists::any_failed(o),
        "is-failed" => lists::is(o, words, &["failed"], 1),
        "status" => status::status(o, words),
        "help" => status::help(o, words),
        "show" => show::show(o, words),
        "cat" => files::cat(o, words),
        "edit" => edit::edit(o, words),
        "reset-failed" => other::reset_failed(o, words),
        "whoami" => other::whoami(o, words),
        "cancel" => other::cancel(o, words),
        "kill" => other::kill(o, words),
        "clean" => other::clean(o, words),
        "freeze" | "thaw" => other::freeze(o, verb, words),
        "daemon-reload" | "daemon-reexec" => other::reload(o, verb),
        "log-level" | "log-target" => other::log(o, verb, words),
        "service-log-level" | "service-log-target" => other::service_log(o, verb, words),
        "service-watchdogs" => other::watchdogs(o, words),
        "show-environment" => other::environment(o),
        "set-environment" => other::set_environment(o, words),
        "unset-environment" => other::unset_environment(o, words),
        "import-environment" => other::import_environment(o, words),
        "set-property" => other::set_property(o, words),
        "bind" => other::bind(o, words),
        "mount-image" => other::mount_image(o, words),
        "switch-root" => power::switch_root(o, words),
        "halt"
        | "poweroff"
        | "reboot"
        | "kexec"
        | "soft-reboot"
        | "sleep"
        | "suspend"
        | "hibernate"
        | "hybrid-sleep"
        | "suspend-then-hibernate"
        | "default"
        | "rescue"
        | "emergency"
        | "exit" => power::power(o, verb, words),
        _ => act::act(o, verb, words),
    }
}

/// Whether the terminal or the file takes more than ASCII. Without a locale it does.
fn unicode() -> bool {
    let set = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
    set.is_none_or(|locale| {
        let locale = locale.to_ascii_lowercase();
        locale.ends_with("utf-8") || locale.ends_with("utf8")
    })
}
fn arrow() -> &'static str {
    if unicode() {
        "→"
    } else {
        "->"
    }
}

/// The sign before a unit in a list.
fn dot() -> &'static str {
    if unicode() {
        "●"
    } else {
        "*"
    }
}

/// How many letters are to be added, dropped, or changed to make one word another.
fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, y) in b.bytes().enumerate() {
            let changed = before + usize::from(x != y);
            before = row[j + 1];
            row[j + 1] = changed.min(before + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// The name of the unit that a word of the command line means.
fn meant(o: &Options, word: &str, kind: &str) -> String {
    let found = bu_unit::meant(word, kind);
    if let Some(escaped) = found.escaped.filter(|_| !o.quiet) {
        let hint = match is_glob(word) {
            true => "",
            false => " (maybe you should use systemd-escape?)",
        };
        bu_sys::eprintln!(
            "Invalid unit name \"{}\" escaped as \"{escaped}\"{hint}.",
            safe(word)
        );
    }
    found.name
}

/// The same for a verb that takes one unit.
fn single(o: &Options, word: &str, kind: &str) -> Did<String> {
    if word.is_empty() {
        return fail("Failed to mangle unit name: Invalid argument");
    }
    Ok(meant(o, word, kind))
}

fn is_glob(word: &str) -> bool {
    word.contains(['*', '?', '['])
}

fn matches(pattern: &str, name: &str) -> bool {
    bu_glob::Pattern::plain(pattern.as_bytes(), bu_glob::Charset::Utf8).matches(name.as_bytes())
}

/// Text for a terminal. Its colors stay, and every other control character is written out, for
/// it can come from a unit, a file, or another machine.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(|c: char| c.is_control() && c != '\n' && c != '\t') {
        out += &rest[..at];
        rest = &rest[at..];
        let color = rest.strip_prefix("\x1b[").and_then(|after| {
            let end = after.find(|c: char| !c.is_ascii_digit() && c != ';')?;
            after[end..].starts_with('m').then_some(end + 3)
        });
        let first = rest.chars().next().map_or(0, char::len_utf8);
        let part = &rest[..color.unwrap_or(first)];
        match color {
            Some(_) => out += part,
            None => out += &safe(part),
        }
        rest = &rest[part.len()..];
    }
    out + rest
}

/// Shows text, with the pager on a terminal.
fn page(o: &Options, text: &str) -> Did<()> {
    let text = match crate::list::terminal() {
        true => clean(text),
        false => text.into(),
    };
    match bu_page::show(o.pager, |out| io::Write::write_all(out, text.as_bytes())) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            fail(format!("{NAME}: {}", bu_sys::errno::reason(&e)))
        }
        _ => Ok(()),
    }
}

/// A path on the command line. One without a slash at its start is of the working folder.
fn absolute(word: &str) -> PathBuf {
    let path = Path::new(word);
    let whole = std::env::current_dir().map_or(path.into(), |dir| dir.join(path));
    whole.components().collect()
}
