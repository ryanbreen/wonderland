<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lastcomm.1. Do not edit it by hand. -->

# lastcomm

List recently run commands from the accounting file.

Compared with **GNU Accounting Utilities 6.6.4**, the version in Debian 13, in all of its [27 test cases](../../userland/lastcomm/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

List the commands that root ran.

```sh
lastcomm --user root
```

## Usage

```
lastcomm [OPTION]... [COMMAND | USER | TERMINAL]...
```

List the commands that process accounting recorded, last first, with their flags, user, terminal, cpu time, and start time. A bare word selects records whose command, user, or terminal matches it. The default file is `/var/log/account/pacct`.

## Options

- **`-f`**, **`--file FILE`**\
  Read FILE; repeat for more. Standard input (`-`) is listed first record first.

- **`--forwards`**\
  List the first commands first.

- **`--command NAME`**, **`--user NAME`**, **`--tty NAME`**\
  Select by one field.

- **`--strict-match`**\
  Require every selection to match. A bare word must then match the command, the user, and the terminal at once.

- **`--print-controls`**\
  Print control characters in names as they are, not as ?.

- **`-p`**, **`--show-paging`**\
  Show minor and major faults and swaps in place of user and terminal.

- **`--pid`**\
  Add the process and parent IDs.

- **`--ahz HZ`**\
  Accepted. Version 3 records always count 100 ticks a second.

## Flags

S ran with privilege, F forked without exec, C used compatibility mode, D dumped core, and X ended by a signal.

## Where it works

On macOS a file that Apple's accton(8) made is read too. Such a record has no process ID, exit status, or count of page faults, and its times are in units of 1/64 second.

On FreeBSD the kernel writes to `/var/account/acct`, and a file that it wrote is read. Its records have times to the microsecond and no process ID, exit status, or count of page faults.

## Related

[accton(8)](accton.md), [sa(8)](sa.md), [dump-acct(8)](dump-acct.md), acct(5)

[Manual page](../../userland/man/pages/man1/lastcomm.1) · [All commands](README.md)
