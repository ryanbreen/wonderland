<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/skill.1. Do not edit it by hand. -->

# skill

Send a signal to chosen processes.

Compared with **procps 4.0.4**, the version in Debian 13, in 10 of its [14 test cases](../../userland/skill/suite).

## Examples

See which processes named firefox there are, and then end them.

```sh
skill -n firefox
skill firefox
```

Stop all programs on a terminal, and let them go on.

```sh
skill -STOP -t pts/3
skill -CONT -t pts/3
```

Kill each sleep of one user, and see what happened.

```sh
skill -KILL -v -u alice -c sleep
```

## Usage

```
skill [-SIGNAL] [OPTION]... EXPRESSION...
```

Send a signal to all processes that match, but not to skill itself. [pkill(1)](pkill.md) and [killall(1)](killall.md) do more of this, and [kill(1)](kill.md) is for a process whose number you know.

## Options

- **`-SIGNAL`**\
  The signal, by name or number, such as `-9`, `-KILL`, and `-SIGKILL`. It is TERM without this. Only the first such word counts, wherever it is.

### What to choose

Each EXPRESSION is one of these. An option may come more than once, and then any of its values will do. A process must match one of every kind that is there.

- **`PID`**\
  The process with this number.

- **`NAME`**\
  Processes with this command name, which is 15 characters at most. Any word that is no number is one, also the name of a user.

- **`-c`**, **`--command=NAME`**\
  The same, also for a name that is a number.

- **`-p`**, **`--pid=PID`**\
  The process with this number, and an error if it is none.

- **`-t`**, **`--tty=TTY`**\
  Processes on this terminal, such as pts/1.

- **`-u`**, **`--user=USER`**\
  Processes of this user, by name or number. The effective user counts.

- **`--ns=PID`**\
  Processes in the same namespaces as this one. Only Linux and Breenix have namespaces.

- **`--nslist=NAME,...`**\
  With `--ns`, compare only these: ipc, mnt, net, pid, user, and uts. Without `--ns`, nothing matches.

### Other options

- **`-n`**, **`--no-action`**\
  Print the numbers of the processes, and change nothing.

- **`-i`**, **`--interactive`**\
  Ask before each process, and go on only after an answer that starts with y.

- **`-v`**, **`--verbose`**\
  Print a line for each process on standard error: its terminal, user, number, and command, and Success or what went wrong.

- **`-l`**, **`--list`**\
  List the names of the signals.

- **`-L`**, **`--table`**\
  List them with their numbers.

- **`-f`**, **`--fast`**, **`-w`**, **`--warnings`**\
  These change nothing, as in the original, but `-f` does not go with `-i` and `-v`.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Exit status

0, also if nothing matched, or if a process could not be signaled, which `-v` tells. 1 for wrong use.

## Notes

Four things are stricter than in the original, which would signal processes that were not meant:

- A user or a terminal that does not exist matches nothing. The original drops that expression, and goes by the others.
- `--ns` without `--nslist` compares all six namespaces. The original compares none, and takes every process.
- A name in `--nslist` that is no namespace is an error. The original passes over it.
- An option after the first word is an option, also with `POSIXLY_CORRECT` in the environment. The original then takes it for the name of a command, so `skill firefox -n` ends firefox.

The original knows a user only by name, and a terminal only without `/dev/`.

## Related

[kill(1)](kill.md), [killall(1)](killall.md), [pkill(1)](pkill.md), [ps(1)](ps.md), signal(7), [snice(1)](snice.md)

[Manual page](../../userland/man/pages/man1/skill.1) · [All commands](README.md)
