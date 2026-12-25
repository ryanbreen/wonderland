//! start-stop-daemon(8): start, stop, or look for the processes of a service.
//! `options` reads the command line, `find` looks for processes, `stop` sends
//! them signals, and `start` runs the program.
#![forbid(unsafe_code)]
mod find;
mod notify;
mod options;
mod start;
mod stop;
#[cfg(test)]
mod tests;

use options::{Command, Options};
use std::{
    ffi::{OsStr, OsString},
    fmt::Display,
    io::{self, IsTerminal, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const NAME: &str = "start-stop-daemon";
/// The exit status when nothing was done, which --oknodo turns into 0.
const NOTHING_DONE: u8 = 1;
/// The exit status of a failure, and of processes that would not die.
const FAILED: u8 = 2;
/// The exit status of a command line that cannot be used.
const USAGE: u8 = 3;
/// What --status answers.
const NOT_RUNNING: u8 = 3;
const UNKNOWN: u8 = 4;

const HELP: &str = "\
Usage: start-stop-daemon -S|-K|-T MATCH... [OPTION...] [-- ARGUMENT...]
Start or stop the processes of a service, or tell whether they run.

  -S, --start            run a program with the ARGUMENTs, unless it runs already
  -K, --stop             send a signal to the processes
  -T, --status           tell with the exit status whether they run
  -H, --help             show this help
  -V, --version          show the version

A process has to satisfy each MATCH:
      --pid PID          its number
      --ppid PID         the number of its parent
  -p, --pidfile FILE     the file that holds its number
  -x, --exec PROGRAM     the program it runs, which --start starts
  -n, --name NAME        its name
  -u, --user USER        its owner, by name or number

With --start:
  -a, --startas PROGRAM  start this program and not that of --exec
  -g, --group GROUP      run as this group
  -c, --chuid USER[:GROUP]
                         run as this user, and with the groups it is in
  -r, --chroot DIR       make DIR the root directory
  -d, --chdir DIR        run in DIR and not in /
  -N, --nicelevel N      add N to the nice value
  -P, --procsched POLICY[:PRIORITY]
                         other, fifo, or rr
  -I, --iosched CLASS[:PRIORITY]
                         idle, best-effort, or real-time
  -k, --umask MASK       set the file mode mask, in octal if it starts with 0
  -b, --background       detach the program and return
  -C, --no-close         leave its files open, with --background
  -O, --output FILE      append its output to FILE, with --background
      --notify-await     wait until it says that it is ready, with --background
      --notify-timeout SECONDS
                         wait this long, and not 60 seconds
  -m, --make-pidfile     write its number to the file of --pidfile

With --stop:
  -s, --signal SIGNAL    the signal, by name or number, and not TERM
  -R, --retry SCHEDULE   see whether the processes end, and go on if not
      --remove-pidfile   remove the file of --pidfile afterward

  -t, --test             only say what would be done
  -o, --oknodo           exit with 0, not 1, when nothing had to be done
  -q, --quiet            say less
  -v, --verbose          say more

SCHEDULE is a number of seconds, or steps with slashes between them: a signal
name, a signal number after a hyphen, seconds to wait, or forever, which repeats
the steps after it. Seconds alone mean SIGNAL/SECONDS/KILL/SECONDS.";

/// Why the command ends early.
#[derive(Debug)]
enum Failure {
    /// The command line cannot be used. --help is pointed to.
    Usage(OsString),
    /// Something went wrong while the command was at work.
    Fatal(OsString),
}

fn fatal(what: &str, subject: &OsStr, error: Option<&io::Error>) -> Failure {
    let mut message = OsString::from(what);
    message.push(subject);
    if let Some(error) = error {
        message.push(format!(" ({})", bu_diag::file_error(error)));
    }
    Failure::Fatal(message)
}

fn usage(message: impl Into<OsString>) -> Failure {
    Failure::Usage(message.into())
}

/// How much to say.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
enum Level {
    Quiet,
    #[default]
    Normal,
    Verbose,
}

/// Write a line of what was done, or of what would be.
fn say(parts: &[&[u8]]) {
    let _ = io::stdout().write_all(&parts.concat());
}

/// Tell somebody who watches how the start goes. The original loses these lines
/// when its output is not a terminal, so scripts never see them.
fn watch(level: Level, line: impl Display) {
    if level == Level::Verbose && io::stdout().is_terminal() {
        let _ = writeln!(bu_sys::stdout(), "{line}");
    }
}

fn warn(message: impl Display) {
    let _ = writeln!(io::stderr(), "{NAME}: warning: {message}");
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, result) = bu_opt::getopt_partial(options::TABLE, &args);
    for option in &parsed.options {
        match option.name {
            "help" => return bu_sys::finish(NAME, writeln!(bu_sys::stdout(), "{HELP}")),
            "version" => {
                return bu_sys::finish(
                    NAME,
                    bu_diag::print_version(NAME, env!("CARGO_PKG_VERSION")),
                )
            }
            _ => (),
        }
    }
    let status = parsed.options.iter().any(|o| o.name == "status");
    let done = result.map_err(usage).and_then(|()| {
        let options = Options::read(&parsed)?;
        match options.command {
            Command::Start => start::run(&options),
            Command::Stop => stop::run(&options),
            Command::Status => find::status(&options),
        }
    });
    let (message, code) = match done {
        Ok(code) => return ExitCode::from(code),
        Err(Failure::Usage(message)) => {
            let help = format!("\nTry '{NAME} --help' for more information.");
            let mut message = message;
            message.push(help);
            (message, USAGE)
        }
        Err(Failure::Fatal(message)) => (message, FAILED),
    };
    let line = [NAME.as_bytes(), b": ", message.as_bytes(), b"\n"].concat();
    let _ = io::stderr().write_all(&line);
    ExitCode::from(if status { UNKNOWN } else { code })
}
