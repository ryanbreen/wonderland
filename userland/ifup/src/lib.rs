//! ifup(8), ifdown(8), ifquery(8), and interfaces(5).
#![forbid(unsafe_code)]
mod config;
#[rustfmt::skip]
mod methods;
mod pattern;
mod run;
use bu_netcfg::{entry, glob, refuse, Args, Net, Result};
use bu_opt::{Arg, Spec};
use config::{reason, say, Reader, Stanza};
use methods::vlan;
use run::Runner;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    process::ExitCode,
};

/// What the program with this name does.
#[derive(Clone, Copy, PartialEq)]
pub enum Task {
    Up,
    Down,
    Query,
}
use Task::*;

const OPTIONS: &[Spec] = &[
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("allow", None, Arg::Required),
    Spec::new("interfaces", Some('i'), Arg::Required),
    Spec::new("state-dir", None, Arg::Required),
    Spec::new("exclude", Some('X'), Arg::Required),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("option", Some('o'), Arg::Required),
    Spec::new("no-mappings", None, Arg::Flag),
    Spec::new("no-scripts", None, Arg::Flag),
    Spec::new("no-loopback", None, Arg::Flag),
    Spec::new("ignore-errors", None, Arg::Flag),
    Spec::new("read-environment", None, Arg::Flag),
];
const CHANGE: &[Spec] = &[
    Spec::new("no-act", Some('n'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
];
const QUERY: &[Spec] = &[
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("state", None, Arg::Flag),
];
fn options(task: Task) -> Vec<Spec> {
    [OPTIONS, if task == Query { QUERY } else { CHANGE }].concat()
}

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    dispatch(Up, env!("CARGO_PKG_VERSION"), args)
}
fn help(task: Task) -> String {
    let (cmd, verb, all, state) = match task {
        Up => ("ifup", "Configure", "\"auto\" interfaces", "configured"),
        Down => (
            "ifdown",
            "Deconfigure",
            "interfaces that are configured",
            "deconfigured",
        ),
        Query => return QUERY_HELP.into(),
    };
    format!(
        "Usage: {cmd} [OPTION]... -a | IFACE[=LOGICAL]...
{verb} network interfaces as /etc/network/interfaces describes them.

  -a, --all              all {all}
      --allow CLASS      only interfaces of an \"allow-CLASS\" line
  -i, --interfaces FILE  read FILE in place of /etc/network/interfaces
      --state-dir DIR    record in DIR what is configured
  -X, --exclude PATTERN  leave out interfaces that match PATTERN
  -n, --no-act           show the commands and run none of them, except the
                           scripts of mappings
  -v, --verbose          show the commands before they run
  -o, --option NAME=VALUE
                         use VALUE for an option of the interfaces file
      --no-mappings      do not look for mappings
      --no-scripts       do not run the programs in /etc/network/if-*.d
      --no-loopback      do not define lo when the file does not
  -f, --force            also when the interface is {state}
      --ignore-errors    go on after a command that fails
      --read-environment take settings from CONFIGURE_INTERFACES,
                           EXCLUDE_INTERFACES, and VERBOSE
  -h, --help             show this help
  -V, --version          show the version"
    )
}
const QUERY_HELP: &str = "Usage: ifquery [OPTION]... IFACE[=LOGICAL]...
       ifquery [OPTION]... --list [IFACE]...
       ifquery [OPTION]... --state [IFACE]...
Show what /etc/network/interfaces says about network interfaces, or which of
them are configured.

  -l, --list             the names of the \"auto\" interfaces, or of each IFACE
                           that the file has
      --state            what is configured, each as IFACE=LOGICAL
  -a, --all              the same as no IFACE, for --list and --state
      --allow CLASS      only interfaces of an \"allow-CLASS\" line
  -i, --interfaces FILE  read FILE in place of /etc/network/interfaces
      --state-dir DIR    read from DIR what is configured
  -X, --exclude PATTERN  leave out interfaces that match PATTERN
  -v, --verbose          name each stanza and mapping script that is used
  -o, --option NAME=VALUE
                         use VALUE for an option of the interfaces file
      --no-mappings      do not look for mappings
      --no-scripts       no effect here
      --no-loopback      do not define lo when the file does not
      --ignore-errors    no effect here
      --read-environment take settings from EXCLUDE_INTERFACES and VERBOSE
  -h, --help             show this help
  -V, --version          show the version";
pub fn dispatch(task: Task, version: &str, args: impl Iterator<Item = OsString>) -> ExitCode {
    let cmd = match task {
        Up => "ifup",
        Down => "ifdown",
        Query => "ifquery",
    };
    entry(cmd, version, &help(task), args, |net, args, out| {
        run(net, args, out, task, cmd, version)
    })
}

fn run(
    net: &mut Net,
    args: Args,
    out: &mut dyn Write,
    task: Task,
    cmd: &str,
    version: &str,
) -> Result<()> {
    let up = task == Up;
    let wrong = |text: &[u8], hint: bool| {
        let hint = match hint {
            true => format!("{cmd}: Use --help for help\n"),
            false => String::new(),
        };
        refuse(
            [cmd.as_bytes(), b": ", text, b"\n", hint.as_bytes()].concat(),
            1,
        )
    };
    let words: Vec<_> = args
        .iter()
        .map(|a| OsStr::from_bytes(a).to_owned())
        .collect();
    let parsed = bu_opt::getopt_native(&options(task), &words)
        .map_err(|text| wrong(text.as_bytes(), true))?;
    let mut file = net.root.join("etc/network/interfaces");
    let mut runner = Runner {
        dir: net.root.join("run/network"),
        net,
        config: Default::default(),
        cmd,
        up,
        dry: false,
        blind: false,
        verbose: false,
        force: false,
        ignore: false,
        scripts: true,
        mappings: true,
        all: false,
        class: None,
        only: None,
        excluded: Vec::new(),
        options: Vec::new(),
        held: Vec::new(),
        told: Default::default(),
    };
    let (mut all, mut loopback, mut default) = (false, true, true);
    let (mut list, mut state) = (false, false);
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        match option.name {
            "help" => return writeln!(out, "{}", help(task)),
            "version" => return writeln!(out, "{}", bu_diag::version_line(cmd, version)),
            "all" => all = true,
            "allow" => runner.class = Some(value.as_bytes().to_vec()),
            "interfaces" => file = PathBuf::from(value),
            "state-dir" => (runner.dir, default) = (PathBuf::from(value), false),
            "exclude" => runner.excluded.push(value.as_bytes().to_vec()),
            "no-act" => runner.dry = true,
            "verbose" => runner.verbose = true,
            "no-mappings" => runner.mappings = false,
            "no-scripts" => runner.scripts = false,
            "no-loopback" => loopback = false,
            "force" => runner.force = true,
            "list" => list = true,
            // The original has no word for this pair in the one order, and
            // takes the last in the other.
            "state" if list => {
                return Err(wrong(b"use either --list or --state", true));
            }
            "state" => state = true,
            "ignore-errors" => runner.ignore = true,
            "read-environment" => {
                let value = |name: &str| std::env::var_os(name).unwrap_or_default();
                runner.blind = task != Query && value("CONFIGURE_INTERFACES") == "no";
                runner.verbose |= value("VERBOSE") == "yes";
                let excluded = value("EXCLUDE_INTERFACES");
                let words = excluded.as_bytes().split(u8::is_ascii_whitespace);
                let words = words.filter(|word| !word.is_empty());
                runner.excluded.extend(words.map(<[u8]>::to_vec));
            }
            _ => {
                let bytes = value.as_bytes();
                let at = bytes.iter().position(|b| *b == b'=').ok_or_else(|| {
                    let text = [b"error in --option \"", bytes, b"\" -- no \"=\" character"];
                    wrong(&text.concat(), false)
                })?;
                if at > 0 {
                    let pair = (bytes[..at].to_vec(), bytes[at + 1..].to_vec());
                    runner.options.push(pair);
                }
            }
        }
    }
    let operands = parsed.operands.iter().map(|w| w.as_bytes().to_vec());
    let operands: Vec<_> = operands.collect();
    let stop = || refuse(Vec::new(), 1);
    if state && (operands.is_empty() || !all) {
        let mut names = operands;
        if names.is_empty() {
            names = runner.configured().ok_or_else(stop)?;
        }
        let mut worked = true;
        for dev in &names {
            worked &= runner.show_state(dev, out)?;
        }
        return worked.then_some(()).ok_or_else(stop);
    }
    match (all, operands.is_empty()) {
        (true, false) => {
            let text = b"either use the --all option, or specify interface(s), but not both";
            return Err(wrong(text, true));
        }
        (true, true) if task == Query && !list => {
            return Err(wrong(b"--all needs --list or --state", true));
        }
        (false, true) if !list => return Err(wrong(b"no interface(s) specified", true)),
        _ => {}
    }

    let name = file.as_os_str().as_bytes();
    let mut reader = Reader::new(cmd, runner.verbose);
    match file.metadata() {
        // Without a file there are no stanzas, except the one for lo.
        Err(e) => {
            let text = b"couldn't open interfaces file \"";
            say(cmd, &[text, name, b"\": ", reason(&e).as_bytes()]);
        }
        Ok(_) => reader.file(&file).map_err(|()| {
            wrong(
                &[b"couldn't read interfaces file \"", name, b"\""].concat(),
                false,
            )
        })?,
    }
    runner.config = reader.config;
    if loopback {
        // One stanza with this method, for any name, takes its place.
        let mut own = runner.config.stanzas.iter();
        if !own.any(|s| s.1.method == b"loopback") {
            let stanza = Stanza {
                family: b"inet".to_vec(),
                method: b"loopback".to_vec(),
                implicit: true,
                ..Stanza::default()
            };
            runner.config.stanzas.push((b"lo".to_vec(), stanza));
        }
        runner.config.allow(b"auto", b"lo", true);
    }
    if !runner.dry && task != Query {
        if !runner.net.fixture() && !bu_sys::netcfg::supported() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "network configuration is not supported on this host",
            ));
        }
        // An interface whose lock cannot be made there has its own message.
        let _ = match default {
            true => fs::create_dir_all(&runner.dir),
            false => fs::create_dir(&runner.dir),
        };
    }

    let renamed = runner.rename().map_err(|()| stop())?;
    let allow = runner.class.clone();
    let class = allow.clone().unwrap_or_else(|| b"auto".to_vec());
    let members: Vec<_> = runner.config.class(&class).to_vec();
    let expand = |runner: &Runner, words: &[Vec<u8>]| -> Vec<_> {
        let pairs = words.iter().flat_map(|word| runner.expand(word));
        let named = pairs.map(|(dev, logical)| {
            let new = renamed.iter().find(|r| r.0 == dev).map(|r| r.1.clone());
            (new.unwrap_or(dev), logical)
        });
        named.collect()
    };
    let members = expand(&runner, &members);
    runner.only = allow
        .is_some()
        .then(|| members.iter().map(|m| m.0.clone()).collect());
    let member = |dev: &[u8]| members.iter().any(|m| m.0 == dev);
    let listed = list && operands.is_empty();
    let mut wanted = match (all, up) {
        _ if listed => members.clone(),
        (true, true) => members.clone(),
        (true, false) => {
            // One that is not configured has nothing to do.
            let mut list = runner.listed().ok_or_else(stop)?;
            list.retain(|dev| {
                let left = runner.config.no_auto_down.iter().any(|p| glob(p, dev));
                !left && (allow.is_none() || member(dev))
            });
            list.into_iter().map(|dev| (dev, None)).collect()
        }
        _ => expand(&runner, &operands),
    };
    wanted.retain(|w| !runner.excludes(&w.0));
    let mut seen = std::collections::HashSet::new();
    wanted.retain(|w| seen.insert((w.0.clone(), w.1.clone().unwrap_or_else(|| w.0.clone()))));
    let mut worked = true;
    if task == Query {
        for (dev, logical) in &wanted {
            let logical = logical.as_deref();
            worked &= match list {
                _ if allow.is_some() && !member(dev) => true,
                true => runner.show_name(dev, logical, out)?,
                false => runner.show(dev, logical, out)?,
            };
        }
        return worked.then_some(()).ok_or_else(stop);
    }
    if all {
        (runner.class, runner.all) = (Some(class), true);
        if !runner.everything(true) {
            return Err(stop());
        }
    }
    for (dev, logical) in &wanted {
        if !all && allow.is_some() && !member(dev) {
            continue;
        }
        let ready = runner.interface(dev, logical.as_deref(), !all);
        worked &= ready;
        if ready && up && !all && allow.is_some() {
            // The VLANs of the class come up with their device.
            for (child, logical) in &members {
                let on_it = vlan(child, &runner.net.root).is_some_and(|v| v.0 == *dev);
                if on_it && !runner.excludes(child) {
                    worked &= runner.interface(child, logical.as_deref(), true);
                }
            }
        }
    }
    if all {
        worked &= !runner.stopped() && runner.everything(false);
    }
    // Each failure had its own line.
    worked.then_some(()).ok_or_else(stop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_lists_every_option() {
        for task in [Up, Down, Query] {
            assert_eq!(bu_opt::unlisted(&options(task), &help(task)), [""; 0]);
        }
    }
}
