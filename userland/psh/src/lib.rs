//! psh, the POSIX shell, following POSIX.1-2024 XCU chapter 2 and sh(1p).
//! Messages and unspecified details follow `bash --posix`, observed as a
//! black box. The engine is that of bash, in bu-shell.
#![forbid(unsafe_code)]
use bu_shell::Program;
use std::{ffi::OsString, process::ExitCode};

static PSH: Program = Program {
    name: "psh",
    version: env!("CARGO_PKG_VERSION"),
    bash: false,
    dash: false,
    loadables: &[],
    help: "\
Usage: psh [OPTION]... [SCRIPT [ARG]...]
       psh [OPTION]... -c COMMANDS [NAME [ARG]...]
       psh [OPTION]... -s [ARG]...
       sh and ash name the same shell.
Run shell commands from a script, a string, or standard input.

  -c  Read the commands from the first operand; NAME becomes $0
  -i  Prompt for commands, as on a terminal
  -l  Start as a login shell: run /etc/profile and ~/.profile first.
      So does a name that begins with a hyphen, as login gives it
  -s  Read standard input, and use the operands as $1, $2, ...

Settings, which set can also change. A plus sign turns one off:
  -a  Export each variable that is assigned
  -b  Report a background job as soon as it ends
  -C  Keep > from replacing a regular file (>| still does)
  -e  Exit when a command fails
  -f  Do not expand pathname patterns
  -h  Remember where commands are
  -m  Control jobs, which is the default for -i on a terminal
  -n  Check the syntax without running commands
  -u  Treat an unset parameter as an error
  -v  Show the input as it is read
  -x  Show each command before it runs
  -o NAME  Set an option by name: allexport, errexit, hashall, ignoreeof,
      monitor, noclobber, noexec, noglob, nolog, notify, nounset, pipefail,
      verbose, vi, or xtrace. Alone, list the settings

  --help     Show this guide
  --version  Show the version
",
};

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_shell::main(&PSH, argv)
}
