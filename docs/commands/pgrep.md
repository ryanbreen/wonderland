<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pgrep.1. Do not edit it by hand. -->

# pgrep

List process IDs matching a name or other criteria.

Compared with **procps 4.0.4**, the version in Debian 13, in 13 of its [14 test cases](../../userland/pgrep/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

List the processes with this exact name, with their command lines.

```sh
pgrep -ax screen
```

## Usage

```
pgrep [OPTION]... [ERE]
```

Apply an extended expression to process names. Supply at least one criterion. Different filters narrow the selection together. The command excludes itself.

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
  Match environment names or `NAME=VALUE` entries. `--cgroup` LIST matches the cgroup v2 paths of `/proc/PID/cgroup`, which Breenix does not provide, so there it matches no process. `-H` requires a handler for the signal selected by `--signal`, normally TERM.

- **`--ns PID`**, **`--nslist LIST`**\
  Match processes that are in the same namespaces as PID: ipc, mnt, net, pid, user, and uts, or those of a LIST with commas, which can also have cgroup and time. Only Linux has namespaces. A process whose namespaces cannot be read is not selected, also with `--inverse`, and it is an error if PID is one.

- **`-n`**, **`-o`**, **`--inverse`**\
  Choose the newest match, the oldest match or the complement. These choices are mutually exclusive.

- **`-l`**, **`-a`**, **`-Q`**, **`-d TEXT`**\
  Add names or full arguments, shell quote arguments or choose a result separator.

- **`-c`**, **`--quiet`**, **`-w`**, **`-v`**\
  Print a count, omit output, include individual threads or invert selection. With `-w` the user and group IDs, the cgroup, and the namespaces are those of each thread.

## Limits

`-m` (`--mrelease`) is refused. Queued values (`-q`) and delivery reports (`-e`) require pkill. A process name is at most 15 bytes long, and the rest of a longer one is cut off. Use `-f` to match a longer name in the command line. The original reads the first 128 KiB of it, so that a word that is cut there can match. This reads all of it, and all of the environment for `--env`, up to 6 MiB, which is the most that a program can be given. A process that shows more is not selected, and a message names it. `-a` and `-Q` list the first 128 KiB of a command line, as the original does, but with `-f` all that was searched.

The original leaves uts out when there is no `--nslist`. It has no message when PID does not exist, and ends with status 1, as when nothing matches. It has none for an unknown name in the list either, and ends with status 2.

## Related

[ps(1)](ps.md), [pidwait(1)](pidwait.md), [pkill(1)](pkill.md)

[Manual page](../../userland/man/pages/man1/pgrep.1) · [All commands](README.md)
