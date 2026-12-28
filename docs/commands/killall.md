<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/killall.1. Do not edit it by hand. -->

# killall

Signal processes by program name.

Compared with **psmisc 23.7**, the version in Debian 13, in all of its [13 test cases](../../userland/killall/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Ask each process with this name to end, after a question for each.

```sh
killall -i -s TERM myjob
```

End the runs of a job that have hung for more than two hours, with all that they started.

```sh
killall -g -o 2h nightly-report
```

## Usage

```
killall [OPTION]... [NAME]...
killall -l
```

Send TERM to matching processes unless a different signal is chosen. With `-u` alone every process of the selected account is a candidate.

A *NAME* with a slash is the path of a program, and means the processes that run its file. Where that file holds many commands, as `bu` does, only those of the command that the path names are meant, so that the end of one is not the end of the shell too. The original goes by the file alone, and signals them all.

## Options

- **`-s SIGNAL`**, **`-SIGNAL`**, **`-u USER`**\
  Choose a signal by name or number or restrict the selection by owner. Unlike the original, this takes the names RTMIN and RTMIN+N of the real-time signals.

- **`-r`**, **`-I`**, **`-e`**\
  Treat names as extended regular expressions, ignore case, or skip uncertain long name matches. They are always skipped, so `-e` changes nothing.

- **`-i`**, **`-w`**, **`-v`**, **`-q`**\
  Confirm each signal, wait for processes to disappear, report delivery or hide missing names.

- **`-g`**, **`--process-group`**\
  Signal the process group of each match, once for all matches in it. `-i` asks once for a group. With `-w` wait until the whole group is gone. If killall is in that group itself, it does not wait for itself, for the processes that it was started by, or for those that have ended and that nobody has collected. The original waits for itself there, without an end.

- **`-o TIME`**, **`--older-than TIME`**, **`-y TIME`**, **`--younger-than TIME`**\
  Take only processes that started before or after that long ago. TIME is a number and one of the units s, m, h, d, w, M, and y, such as 90s. A month has 28 days, and a year 336.

- **`-n PID`**, **`--ns PID`**\
  Take only processes in the PID namespace of this one, such as those of a container. Only Linux has namespaces.

- **`-l`**, **`--list`**\
  List the names of the signals.

A process counts for the first name that it has, so that one given twice has no process the second time, and neither has a name whose processes are in a group that has the signal already. The exit status is then 1, as in the original.

## Limits

Breenix processes have no security context, so `-Z` (`--context`) selects no process: a name then has no process found, and `-Z` alone exits 0 without sending a signal. The original goes by the names alone when another option comes before `-Z`.

A TIME such as 1h30m is refused. The original takes it for 1h. A PID for `-n` that is not running, or whose namespace cannot be read, is an error, where the original signals the processes of every namespace.

`-g` leaves the process groups 0 and 1 alone, and says so: kill(2) takes them for the group of the caller and for every process. The first process of a container often leads group 1, and a command that docker exec runs has group 0.

A process name is at most 15 bytes long, and the rest of a longer one is cut off. killall then looks for the whole name in the program's path and arguments. If they do not have it, a process that has the first 15 bytes in common gets no signal, and a message names it. The original signals one without arguments then, unless `-e` is given.

## Related

[kill(1)](kill.md), [pkill(1)](pkill.md)

[Manual page](../../userland/man/pages/man1/killall.1) · [All commands](README.md)
