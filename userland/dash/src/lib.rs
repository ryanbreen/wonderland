//! dash, the small POSIX shell that is `/bin/sh` on Debian. Its language, its
//! messages, and its statuses follow Debian's dash, observed as a black box.
//! The engine is that of bash and psh, in bu-shell.
#![forbid(unsafe_code)]
use bu_shell::Program;
use std::{ffi::OsString, process::ExitCode};

static DASH: Program = Program {
    name: "dash",
    version: env!("CARGO_PKG_VERSION"),
    bash: false,
    dash: true,
    loadables: &[],
    help: "\
Usage: dash [OPTION]... [SCRIPT [ARG]...]
       dash [OPTION]... -c COMMANDS [NAME [ARG]...]
       dash [OPTION]... -s [ARG]...
Run shell commands from a script, a string, or standard input.

  -c  Read the commands from the first operand; NAME becomes $0
  -i  Prompt for commands, as on a terminal
  -l  Start as a login shell: run /etc/profile and ~/.profile first.
      So does a name that begins with a hyphen, as login gives it
  -s  Read standard input, and use the operands as $1, $2, ...

Settings, which set can also change. A plus sign turns one off:
  -a  Export each variable that is assigned
  -b  Accepted; news of a job comes before the next prompt
  -C  Keep > from replacing a regular file (>| still does)
  -e  Exit when a command fails
  -E  Accepted, as -V is; lines are typed without an editor
  -f  Do not expand pathname patterns
  -I  Do not exit at the end of what a terminal sends
  -m  Control jobs, which is the default for -i on a terminal
  -n  Check the syntax without running commands
  -p  Keep an effective user or group that is not the real one, which
      is given up without it
  -u  Treat an unset parameter as an error
  -v  Show the input as it is read
  -x  Show each command before it runs
  -o NAME  Set an option by name: allexport, emacs, errexit, ignoreeof,
      interactive, monitor, noclobber, noexec, noglob, notify, nounset,
      pipefail, privileged, stdin, verbose, vi, or xtrace. debug and nolog
      change nothing. Alone, list the settings

  --help     Show this guide
  --version  Show the version
",
};

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_shell::main(&DASH, argv)
}
