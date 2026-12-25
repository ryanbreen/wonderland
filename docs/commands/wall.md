<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/wall.1. Do not edit it by hand. -->

# wall

Broadcast a notice to login terminals.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [4 test cases](../../userland/wall/suite).

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Examples

Send a message to everybody who is logged in.

```sh
wall Maintenance begins at noon
```

## Usage

```
wall [-n] [-t SECONDS] [-g GROUP] [MESSAGE ... | FILE]
```

Read standard input with no operands. Otherwise, join the words of the message with spaces, or read a single named file. When running with elevated group privileges, only root may use a file operand. A message from a file or standard input can have 64 KiB. Send nothing and fail if it is longer.

Wrap and pad the notice to 79 columns and end each row with a carriage return and a newline. Skip terminals that cannot be opened for writing. The standalone program runs with group tty.

## Options

- **`-n`**, **`--nobanner`**\
  Omit the heading for a broadcast from root. Other callers retain the heading.

- **`-t`**, **`--timeout SECONDS`**\
  Allow this many seconds per terminal. Use a positive integer. The default is 300. A terminal that has stopped its output does not delay the others. The command returns when each terminal has the notice or its time is over.

- **`-g`**, **`--group GROUP`**\
  Address logins belonging to a group given by name or number.

## Related

[mesg(1)](mesg.md), [who(1)](who.md), [write(1)](write.md)

[Manual page](../../userland/man/pages/man1/wall.1) · [All commands](README.md)
