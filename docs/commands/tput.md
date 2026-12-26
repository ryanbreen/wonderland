<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tput.1. Do not edit it by hand. -->

# tput

Query terminal features or emit control sequences.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [41 test cases](../../userland/tput/suite).

> [!NOTE]
> **Limits:** The delays that some old terminals ask for are not sent.

## Examples

Write bold and green from here on.

```sh
tput bold setaf 2
```

## Usage

```
tput [-xv] [-T TYPE] CAPABILITY [PARAMETER ...] ...
tput [-xv] [-T TYPE] -S
```

Look up each CAPABILITY in the terminal's description, by its terminfo name, such as bold, setaf, cup, colors, or am. A string is written, with the parameters put in where it takes any. A number is printed, or `-1` when the terminal has none. A feature that is true or false prints nothing and gives the status.

- **`cols`**, **`lines`**\
  Print the size of the window, or the size in the description.

- **`clear`**\
  Clear the screen and the scrollback, as [clear(1)](clear.md) does.

- **`init`**, **`reset`**\
  Set the terminal up as [tset(1)](tset.md) and [reset(1)](reset.md) do, with the strings written to standard output.

- **`longname`**\
  Print the description of the terminal.

TERMINFO names a directory to look in first, or holds a compiled entry itself: hex: or b64: with the entry in hexadecimal or base64, as `tic -I -Q` prints it. Each place in `TERMINFO_DIRS`, with colons between them, may do the same.

## Options

- **`-T TYPE`**\
  Select a terminal explicitly and disregard LINES and COLUMNS.

- **`-S`**\
  Read requests from standard input, one line at a time.

- **`-x`**\
  Keep scrollback on clear.

- **`-v`**\
  Accepted, and has no effect. The reference shows a few more warnings with it.

## Exit status

0 when every request succeeds, 1 when the terminal lacks a string or a feature, 2 for a usage error or a terminal that cannot be cleared, 3 for an unknown terminal, and 4 for an unknown capability. With `-S`, 4 more than the number of lines that failed.

## Related

[clear(1)](clear.md), [reset(1)](reset.md), [tset(1)](tset.md)

[Manual page](../../userland/man/pages/man1/tput.1) · [All commands](README.md)
