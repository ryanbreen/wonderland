<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/killall.1. Do not edit it by hand. -->

# killall

Signal processes by program name.

Compared with **psmisc 23.7**, the version in Debian 13, in 10 of its [11 test cases](../../userland/killall/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Ask each process with this name to end, after a question for each.

```sh
killall -i -s TERM myjob
```

## Usage

```
killall [OPTION]... [NAME]...
```

Send TERM to matching processes unless a different signal is chosen. With `-u` alone every process of the selected account is a candidate.

## Options

- **`-s SIGNAL`**, **`-SIGNAL`**, **`-u USER`**\
  Choose a signal by name or number or restrict the selection by owner. Unlike the original, this takes the names RTMIN and RTMIN+N of the real-time signals.

- **`-r`**, **`-I`**, **`-e`**\
  Treat names as extended regular expressions, ignore case, or skip uncertain long name matches. They are always skipped, so `-e` changes nothing.

- **`-i`**, **`-w`**, **`-v`**, **`-q`**\
  Confirm each signal, wait for processes to disappear, report delivery or hide missing names.

## Limits

Breenix processes have no security context, so `-Z` (`--context`) selects no process: a name then has no process found, and `-Z` alone exits 0 without sending a signal. Namespaces (`-n`, `--ns`) are refused. A process name is at most 15 bytes long, and the rest of a longer one is cut off. killall then looks for the whole name in the program's path and arguments. If they do not have it, a process that has the first 15 bytes in common gets no signal, and a message names it. The original signals one without arguments then, unless `-e` is given.

## Related

[kill(1)](kill.md), [pkill(1)](pkill.md)

[Manual page](../../userland/man/pages/man1/killall.1) · [All commands](README.md)
