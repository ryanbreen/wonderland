<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/snice.1. Do not edit it by hand. -->

# snice

Change the priority of chosen processes.

Compared with **procps 4.0.4**, the version in Debian 13, in 9 of its [10 test cases](../../userland/snice/suite).

## Examples

Let every compiler step back.

```sh
snice +10 rustc
```

See what matches first.

```sh
snice -n -u alice -c make
```

## Usage

```
snice [+N | -N] [OPTION]... EXPRESSION...
```

Set the nice value of all processes that match. A process with a higher one gets less of the processor when others want it too. [renice(1)](renice.md) does the same for processes whose numbers you know.

## Options

- **`+N`**, **`-N`**\
  The nice value, from `-20` to 19, and 4 without this. A value beyond that counts as the nearest one. Only root may lower the value of a process. The last such word counts, wherever it is.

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

0, also if nothing matched, or if a process could not be changed, which `-v` tells. 1 for wrong use.

## Notes

Four things are stricter than in the original, which would change processes that were not meant:

- A user or a terminal that does not exist matches nothing. The original drops that expression, and goes by the others.
- `--ns` without `--nslist` compares all six namespaces. The original compares none, and takes every process.
- A name in `--nslist` that is no namespace is an error. The original passes over it.
- An option after the first word is an option, also with `POSIXLY_CORRECT` in the environment. The original then takes it for the name of a command, so `snice firefox -n` changes firefox.

The original knows a user only by name, and a terminal only without `/dev/`.

## Related

[nice(1)](nice.md), [ps(1)](ps.md), [renice(1)](renice.md), [skill(1)](skill.md)

[Manual page](../../userland/man/pages/man1/snice.1) · [All commands](README.md)
