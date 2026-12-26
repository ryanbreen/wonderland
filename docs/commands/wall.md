<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/wall.1. Do not edit it by hand. -->

# wall

Broadcast a notice to login terminals.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [6 test cases](../../userland/wall/suite).

> [!NOTE]
> See [Differences](#differences) for what is missing or different.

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

Wrap the notice at 79 columns and end each row with a carriage return and a newline. Rows are padded to 79 columns, except for the last one of a message that the command line has. The heading names the sender, the terminal of standard output, or "somewhere" when that is none, and the time, and it is cut at 79 columns. Skip terminals that cannot be opened for writing. The standalone program runs with group tty.

## Options

- **`-n`**, **`--nobanner`**\
  Omit the heading for a broadcast from root. Other callers retain the heading, and have a warning.

- **`-t`**, **`--timeout SECONDS`**\
  Allow this many seconds per terminal. Use a positive integer. The default is 300. A terminal that has stopped its output does not delay the others. The command returns when each terminal has the notice or its time is over.

- **`-g`**, **`--group GROUP`**\
  Address logins belonging to a group given by name or number. One that does not exist is an error.

## Differences

The original passes on a carriage return in the message, so that the blanks that pad the row cover the text before it, as in a file with the line ends of Windows. This program shows it as `^M`. The original also leaves out the end of the last line of a file that has none. A user ID without an account is the sender's name here, and \<someone> there.

`-g` 0 reaches everybody with the original, and only the logins of group 0, such as root's, here. Letters outside ASCII are sent as they are, also in the C locale, where the original writes the number of each byte, such as \\303. Tabs become spaces here, and the original passes them on. The original leaves out some bytes of a binary file, such as the rest of a line after a zero byte.

## Related

[mesg(1)](mesg.md), [who(1)](who.md), [write(1)](write.md)

[Manual page](../../userland/man/pages/man1/wall.1) · [All commands](README.md)
