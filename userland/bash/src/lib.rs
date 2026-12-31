//! bash, the shell of bash(1), on the engine that it shares with psh.
#![forbid(unsafe_code)]
mod loadables;

use bu_shell::Program;
use std::{ffi::OsString, process::ExitCode};

static BASH: Program = Program {
    name: "bash",
    version: env!("CARGO_PKG_VERSION"),
    bash: true,
    dash: false,
    loadables: loadables::TABLE,
    help: "\
Usage: bash [OPTION]... [SCRIPT [ARG]...]
       bash [OPTION]... -c COMMANDS [NAME [ARG]...]
       bash [OPTION]... -s [ARG]...
Run shell commands from a script, a string, or standard input.

Long options, which come before the others:
  --debugger     Run the debugger bashdb first, if it is installed
  --dump-po-strings  Like -D, as a catalog for gettext
  --dump-strings  List the strings $\"...\", like -D
  --login        Start as a login shell, like -l
  --init-file F  Read F in place of ~/.bashrc, as --rcfile does
  --noediting    Read lines at a terminal without the editor
  --noprofile    Do not read the startup files of a login shell
  --norc         Do not read ~/.bashrc
  --posix        Follow POSIX where bash differs from it
  --pretty-print  Print the commands in a regular layout, and run nothing
  --rcfile F     Read F in place of ~/.bashrc
  --restricted   Refuse to leave the directory and its commands, like -r
  --verbose      Show the input as it is read, like -v
  --help         Show this guide
  --version      Show the version

  -c  Read the commands from the first operand; NAME becomes $0
  -D  List the strings $\"...\", and run nothing
  -i  Prompt for commands, as on a terminal, and read ~/.bashrc first
  -l  Start as a login shell: run /etc/profile, and then the first of
      ~/.bash_profile, ~/.bash_login, and ~/.profile
  -r  Refuse cd, a / in a command, and output to files, among others
  -s  Read standard input, and use the operands as $1, $2, ...
  -O NAME  Turn on an option of shopt. +O turns it off

Settings, which set can also change. A plus sign turns one off:
  -a  Export each variable that is assigned
  -b  Report a background job as soon as it ends
  -B  Expand braces, which is the default
  -C  Keep > from replacing a regular file (>| still does)
  -e  Exit when a command fails
  -E  Let functions and subshells have the trap for ERR
  -f  Do not expand pathname patterns
  -h  Remember where commands are
  -H  Expand ! from the history, which is the default for a prompt
  -k  Take each NAME=VALUE of a command as one of its assignments
  -m  Control jobs, which is the default for -i on a terminal
  -n  Check the syntax without running commands
  -p  Take nothing but variables from the environment, and keep another user
  -P  Resolve symbolic links in cd and pwd
  -t  Exit after one command
  -T  Let functions and subshells have the traps for DEBUG and RETURN
  -u  Treat an unset parameter as an error
  -v  Show the input as it is read
  -x  Show each command before it runs
  -o NAME  Set an option by name, as set -o lists them
",
};

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_shell::main(&BASH, argv)
}
