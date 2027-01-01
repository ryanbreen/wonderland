<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dash.1. Do not edit it by hand. -->

# dash

Run the shell scripts of a system.

Compared with **dash 0.5.12**, the version in Debian 13, in 89 of its [92 test cases](../../userland/dash/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Settings](#settings) · [Built-in commands](#built-in-commands) · [Environment](#environment) · [Exit status](#exit-status) · [Related](#related)

## Examples

Check that a script has no mistake in its syntax, and nothing that dash cannot read.

```sh
dash -n ./configure
```

Stop a script at the first command that fails, and show each one.

```
#!/bin/dash
set -eux
mkdir -p build
cp *.conf build/
```

## Usage

```
dash [option]... [script [argument]...]
dash [option]... -c commands [name [argument]...]
dash [option]... -s [argument]...
```

A small shell for scripts, which starts fast. Its language is that of POSIX with few additions, and what it accepts, what it says of a mistake, and its statuses are those of Debian's dash, which is `/bin/sh` there. So a script for `/bin/sh` that needs what only [bash(1)](bash.md) has fails here as it does there. To type commands all day, [bash(1)](bash.md) and [psh(1)](psh.md) do more: they edit the line, complete words, and keep a history.

With no script and no `-c`, read commands from standard input. Prompt for them when standard input and standard error are terminals.

## Options

- **`-c`**\
  Run the commands in the first operand. The next operand becomes `$0`, and the rest become `$1`, `$2`, and so on.

- **`-i`**\
  Prompt, and go on after an error in a command. After an error in the commands of `-c` the shell reads standard input.

- **`-l`**\
  Start as a login shell. Run `/etc/profile` and then `.profile` in the home directory, when they exist, before any other command. A name that begins with a hyphen, as [login(1)](login.md) gives it, does the same.

- **`-s`**\
  Read commands from standard input, and use the operands as `$1`, `$2`, and so on.

## Limits

- There is no editor for the line, no history, and no `fc`. `-E` and `-V` only change what `set -o` shows.
- A character is a byte in every locale. A letter with an accent is two of them in UTF-8, for ? in a pattern and for `${#name}`.
- `alias` and `hash` list names in the order of the alphabet. A line of `jobs` shows the redirections of the command too, and every pattern of a `case`.
- An error that comes from a deep recursion, as of a file that reads itself with a dot, ends the shell with a message.

## Settings

Give these when dash starts, or later with `set`. A plus sign in place of the hyphen turns one off.

- **`-a`**, **`-o allexport`**\
  Export each variable that is assigned.

- **`-C`**, **`-o noclobber`**\
  Refuse to replace a regular file with >. Use >| to replace one anyway.

- **`-e`**, **`-o errexit`**\
  Exit when a command fails, except in a condition, before && or ||, or after !.

- **`-f`**, **`-o noglob`**\
  Keep \*, ?, and \[ as they are.

- **`-I`**, **`-o ignoreeof`**\
  Do not leave an interactive shell at the end of what the terminal sends.

- **`-m`**, **`-o monitor`**\
  Give each job its own process group, and let `fg` and `bg` move it. This needs a terminal, and is on from the start in an interactive shell.

- **`-n`**, **`-o noexec`**\
  Check the syntax only.

- **`-u`**, **`-o nounset`**\
  Treat an unset parameter as an error.

- **`-v`**, **`-o verbose`**\
  Write the input to standard error as it is read.

- **`-x`**, **`-o xtrace`**\
  Write each command to standard error before it runs, after the value of `PS4`.

- **`-o pipefail`**\
  Give a pipeline the status of its last command that failed.

- **`-p`**, **`-o privileged`**\
  Keep an effective user or group that is not the real one. Without it, dash goes back to the real ones before it reads anything, and ends if it cannot. `+p` does so later. With it, dash runs neither `~/.profile` nor the file of `ENV`, which belong to the caller.

- **`-b`**, **`-o notify`**, **`-E`**, **`-o emacs`**, **`-V`**, **`-o vi`**, **`-o nolog`**, **`-o debug`**\
  Accepted, and shown by `set -o`, but they change nothing. [Limits](#limits) has more.

- **`-o`**\
  Alone, list the settings. `+o` lists them as commands that restore them.

## Built-in commands

Special: `.`, `:`, `break`, `continue`, `eval`, `exec`, `exit`, `export`, `readonly`, `return`, `set`, `shift`, `times`, `trap`, and `unset`. An error in one of these ends a script. Run it through `command` to go on.

Regular: `[`, `alias`, `bg`, `cd`, `chdir`, `command`, `echo`, `false`, `fg`, `getopts`, `hash`, `jobs`, `kill`, `local`, `printf`, `pwd`, `read`, `test`, `true`, `type`, `ulimit`, `umask`, `unalias`, and `wait`.

`echo` expands \\n, \\t, \\0NNN, and the other escapes of POSIX always, and its only option is `-n`. `read` has `-r` and `-p PROMPT`. In a function, `local NAME=VALUE` keeps a variable to the function, and `local -` the settings of `set`.

## Environment

- **`ENV`**\
  An interactive shell first runs the file that this names, after parameter expansion.

- **`HOME`**, **`IFS`**, **`PATH`**, **`CDPATH`**, **`PS1`**, **`PS2`**, **`PS4`**\
  As POSIX describes them. IFS is never taken from the environment.

- **`MAIL`**, **`MAILPATH`**, **`MAILCHECK`**\
  Files of mail that an interactive shell looks at before a prompt, and how many seconds it waits between two looks.

## Exit status

The status of the last command, or of `exit`. A syntax error, a wrong option, and an error in a special built-in command give 2. A command that was not found gives 127, and one that cannot run gives 126. A command that a signal ended gives 128 plus the number of the signal.

## Related

[bash(1)](bash.md), [env(1)](env.md), [kill(1)](kill.md), [printf(1)](printf.md), [psh(1)](psh.md), [test(1)](test.md)

[Manual page](../../userland/man/pages/man1/dash.1) · [All commands](README.md)
