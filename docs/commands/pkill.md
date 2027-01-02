<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pkill.1. Do not edit it by hand. -->

# pkill

Signal processes selected by name and attributes.

Compared with **procps 4.0.4**, the version in Debian 13, in 13 of its [14 test cases](../../userland/pkill/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Tell by the exit status whether a process with this name runs. Signal 0 does nothing to it.

```sh
pkill -0 -x screen
```

## Usage

```
pkill [OPTION]... [ERE]
```

Match an extended expression against process names. Check a selection with pgrep first. The default signal is TERM. Signal zero checks for a match and permission without delivering a signal.

## Options

A LIST has commas between its words. The last of an option that is given twice counts, so that `-u` root `-u` 1234 signals the processes of user 1234 alone. For `-SIGNAL`, see below.

- **`-f`**, **`-x`**, **`-i`**, **`-A`**\
  Match the command line, require a whole match, fold case or skip ancestors.

- **`-p LIST`**, **`-P LIST`**, **`-g LIST`**, **`-s LIST`**\
  Select process IDs, parents, process groups or sessions.

- **`-u LIST`**, **`-U LIST`**, **`-G LIST`**\
  Select effective users, real users or real groups.

- **`-t LIST`**, **`-r LIST`**, **`-O SECONDS`**\
  Select terminals, process states, or processes that are at least so old. The states are the letters that ps shows, and need no commas: ST is S and T. A fraction of a second is dropped.

- **`-F FILE`**, **`-L`**\
  Read an ID from the start of a file, and leave the rest of the file alone. `-L` requires that file to be locked and fails without `-F`. A file that cannot be read, or does not start with an ID, ends the run with status 1.

- **`--env LIST`**, **`-H`**\
  Match environment names or `NAME=VALUE` entries. `--cgroup` LIST matches the cgroup v2 paths of `/proc/PID/cgroup`, which Breenix does not provide, so there it matches no process. `-H` requires a handler for the chosen signal, normally TERM.

- **`--ns PID`**, **`--nslist LIST`**\
  Match processes that are in the same namespaces as PID: cgroup, ipc, mnt, net, pid, and time, or those of a LIST with commas, which can also have user and uts. Only Linux and Breenix have namespaces. A process whose namespaces cannot be read is not selected, also with `--inverse`, and it is an error if PID is one.

- **`-n`**, **`-o`**, **`--inverse`**\
  Choose the newest match, the oldest match or the complement. These choices are mutually exclusive.

- **`-SIGNAL`**, **`--signal SIGNAL`**, **`-q INTEGER`**\
  Choose the signal or queue it with a signed integer value. The first `-SIGNAL` word counts wherever it stands, even after `--` or where an option expects a value. A second one is an invalid option. A real-time signal is RTMIN, RTMIN+N, or its number. On Linux, RTMIN is 34. On macOS, `-q` with KILL sends the signal directly because no handler can receive its value. Other queued deliveries are unavailable there.

- **`-e`**, **`-c`**\
  Report deliveries or print a count.

- **`--list-full`**\
  With `-e`, name each process by its whole command line. Without `-e` this has no effect.

- **`--lightweight`**\
  Select individual threads. The signal goes to the process of each, so a process gets it once for every thread that is selected. With `--inverse`, one thread that does not match is enough: when worker has a thread named helper, pkill `--lightweight` `--inverse` worker signals worker too, as the original does.

- **`--list-name`**, **`--delimiter TEXT`**\
  Taken without effect, as by the original. They are for the list of pgrep.

## Limits

`-m` (`--mrelease`) is refused. Debian's pkill, of procps 4.0.4, does not have it either, nor `-p` and `--env`. In both, `--pid` is short for `--pidfile`.

`-q` refuses an empty value, a word, and a number that is too large, with status 2. The original takes them, and sends 0 or the lower half of the number.

Without a pattern, the original's `-e` leaves out the name: " killed (pid 42)".

A process name is at most 15 bytes long, and the rest of a longer one is cut off. Use `-f` to match a longer name in the command line. The original reads the first 128 KiB of it, so that a word that is cut there can match. This reads all of it, and all of the environment for `--env`, up to 6 MiB, which is the most that a program can be given. A process that shows more is not selected, and a message names it.

The original takes an empty word in a list for the number 0. So `-u` with "1234," also selects the processes of root there, and `-g` and `-s` those of its own process group or session. Here an empty word is passed over, and a list without any other is an error, as is a number that is too large for an ID.

The original takes `-O` 5m for 5 seconds, and a word without a number for 0, which is every process. Both are refused here. It often takes a process that has just started for one that is 3 seconds old.

Of the names in `--nslist` the original compares only the last one. Here all of them count. It has no message when the PID of `--ns` does not exist, and ends with status 1, as when nothing matches. It has none for an unknown name in the list either, and ends with status 2.

With `-f`, a shell whose own command line has the pattern matches too, as in sh `-c` 'pkill `-f` NAME'. The pkill of macOS leaves out the programs that started it. A pattern such as \[N]AME does not match itself.

## Related

[pgrep(1)](pgrep.md), [kill(1)](kill.md)

[Manual page](../../userland/man/pages/man1/pkill.1) · [All commands](README.md)
