<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pkill.1. Do not edit it by hand. -->

# pkill

Signal processes selected by name and attributes.

Compared with **procps 4.0.4**, the version in Debian 13, in 9 of its [10 test cases](../../userland/pkill/suite).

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

- **`-f`**, **`-x`**, **`-i`**, **`-A`**\
  Match the command line, require a whole match, fold case or skip ancestors.

- **`-p LIST`**, **`-P LIST`**, **`-g LIST`**, **`-s LIST`**\
  Select process IDs, parents, process groups or sessions.

- **`-u LIST`**, **`-U LIST`**, **`-G LIST`**\
  Select effective users, real users or real groups.

- **`-t LIST`**, **`-r LIST`**, **`-O SECONDS`**\
  Select terminals, process states or processes older than a given age.

- **`-F FILE`**, **`-L`**\
  Read an ID from the start of a file, and leave the rest of the file alone. `-L` requires that file to be locked and fails without `-F`. A file that cannot be read, or does not start with an ID, ends the run with status 1.

- **`--env LIST`**, **`-H`**\
  Match environment names or `NAME=VALUE` entries. `--cgroup` LIST matches the cgroup v2 paths of `/proc/PID/cgroup`, which Breenix does not provide, so there it matches no process. `-H` requires a handler for the chosen signal, normally TERM.

- **`--ns PID`**, **`--nslist LIST`**\
  Match processes that are in the same namespaces as PID: ipc, mnt, net, pid, user, and uts, or those of a LIST with commas, which can also have cgroup and time. Only Linux has namespaces. A process whose namespaces cannot be read is not selected, also with `--inverse`, and it is an error if PID is one.

- **`-n`**, **`-o`**, **`--inverse`**\
  Choose the newest match, the oldest match or the complement. These choices are mutually exclusive.

- **`-SIGNAL`**, **`--signal SIGNAL`**, **`-q INTEGER`**\
  Choose the signal or queue it with a signed integer value. The first `-SIGNAL` word counts wherever it stands, even after `--` or where an option expects a value. A second one is an invalid option. A real-time signal is RTMIN, RTMIN+N, or its number. On Linux, RTMIN is 34. On macOS, `-q` with KILL sends the signal directly because no handler can receive its value. Other queued deliveries are unavailable there.

- **`-e`**, **`-c`**\
  Report deliveries or print a count.

## Limits

`-m` (`--mrelease`) is refused. Thread selection with `-w` and pgrep output options `-l`, `-a`, `-d`, `-Q` and `--quiet` are refused. Use `--inverse` for inversion. A process name is at most 15 bytes long, and the rest of a longer one is cut off. Use `-f` to match a longer name in the command line. The original reads the first 128 KiB of it, so that a word that is cut there can match. This reads all of it, and all of the environment for `--env`, up to 6 MiB, which is the most that a program can be given. A process that shows more is not selected, and a message names it.

The original leaves uts out when there is no `--nslist`. It has no message when PID does not exist, and ends with status 1, as when nothing matches. It has none for an unknown name in the list either, and ends with status 2.

## Related

[pgrep(1)](pgrep.md), [kill(1)](kill.md)

[Manual page](../../userland/man/pages/man1/pkill.1) · [All commands](README.md)
