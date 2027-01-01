<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pidwait.1. Do not edit it by hand. -->

# pidwait

Wait for processes selected by name or ID.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [14 test cases](../../userland/pidwait/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Wait until the process whose number is in a file ends.

```sh
pidwait -F job.pid
```

## Usage

```
pidwait [OPTION]... [ERE]
```

Select processes once and wait for the original matches to exit. The expression is an extended regular expression on the process name. A PID file can supply the selection without a pattern.

## Options

A LIST has commas between its words. The last of an option that is given twice counts, so that `-u` root `-u` 1234 selects the processes of user 1234 alone.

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
  Match environment names or `NAME=VALUE` entries. `--cgroup` LIST matches the cgroup v2 paths of `/proc/PID/cgroup`, which Breenix does not provide, so there it matches no process. `-H` requires a handler for the signal selected by `--signal`, normally TERM.

- **`--ns PID`**, **`--nslist LIST`**\
  Match processes that are in the same namespaces as PID: cgroup, ipc, mnt, net, pid, and time, or those of a LIST with commas, which can also have user and uts. Only Linux and Breenix have namespaces. A process whose namespaces cannot be read is not selected, also with `--inverse`, and it is an error if PID is one.

- **`--list-full`**\
  With `-e`, name each process by its whole command line. Without `-e` this has no effect.

- **`--list-name`**, **`--delimiter TEXT`**, **`--queue VALUE`**\
  Taken without effect, as by the original. They are for pgrep and pkill.

- **`-n`**, **`-o`**, **`--inverse`**\
  Choose the newest match, the oldest match or the complement. These choices are mutually exclusive.

- **`-w`**, **`-c`**, **`-v`**\
  Select individual threads, report a count or invert the match. With `-w` the user and group IDs, the cgroup, and the namespaces are those of each thread.

- **`-e`**\
  Name each process before waiting for it. When that or the count cannot be written, the wait goes on, and the status is 1 after it.

## Limits

Debian's pidwait, of procps 4.0.4, refuses `-p`, `-v`, `-w`, and `--env`. It has `-v` and `-w` under their long names only, `--inverse` and `--lightweight`. In both, `--pid` is short for `--pidfile`.

This waits until every process that was selected has ended. When a parent collects several at once, the original can end before the last of them.

A process name is at most 15 bytes long, and the rest of a longer one is cut off. Use `-f` to match a longer name in the command line. The original reads the first 128 KiB of it, so that a word that is cut there can match. This reads all of it, and all of the environment for `--env`, up to 6 MiB, which is the most that a program can be given. A process that shows more is not selected, and a message names it.

The original takes an empty word in a list for the number 0. So `-u` with "1234," also selects the processes of root there, and `-g` and `-s` those of its own process group or session. Here an empty word is passed over, and a list without any other is an error, as is a number that is too large for an ID.

The original takes `-O` 5m for 5 seconds, and a word without a number for 0, which is every process. Both are refused here. It often takes a process that has just started for one that is 3 seconds old.

Of the names in `--nslist` the original compares only the last one. Here all of them count. It has no message when the PID of `--ns` does not exist, and ends with status 1, as when nothing matches. It has none for an unknown name in the list either, and ends with status 2.

## Related

[pgrep(1)](pgrep.md), [pidof(1)](pidof.md)

[Manual page](../../userland/man/pages/man1/pidwait.1) · [All commands](README.md)
