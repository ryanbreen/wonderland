<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/reset.1. Do not edit it by hand. -->

# reset

Restore a terminal that a program left unusable.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in 12 of its [13 test cases](../../userland/reset/suite).

> [!NOTE]
> **Limits:** A `-m` mapping by line speed is an error. The delays that some old terminals ask for are not sent, and a program that a description names (iprog) is not run.

## Examples

Repair a terminal that shows garbage.

```sh
reset
```

## Usage

```
reset [OPTION]... [TERM]
```

Restore the modes of the terminal to those of a new one, give each control key that has none its usual character, and send the strings that reset this kind of terminal to standard error. They come from the description of TERM, or of `$TERM`, in the terminfo database. The erase, line kill, and interrupt keys are reported when they changed or are unusual.

The terminal is the first of standard error, standard output, standard input, and `/dev/tty` that is one. An unknown terminal type is asked for. If the terminal does not show what you type, end the command with `^J`.

TERMINFO names a directory to look in first, or holds a compiled entry itself: hex: or b64: with the entry in hexadecimal or base64, as `tic -I -Q` prints it. Each place in `TERMINFO_DIRS`, with colons between them, may do the same.

## Options

- **`-q`**, **`-`**\
  Print the terminal type that would be used, and change nothing.

- **`-r`**, **`-s`**\
  Report the terminal type on standard error with `-r`. Print a shell command that sets TERM with `-s`, in the syntax of csh when `$SHELL` ends in csh.

- **`-c`**, **`-w`**\
  Set only the modes and the keys, or only the window size, which is set when the terminal gives none. Without either option, both are set. The modes are restored even with `-w`, as the original does; tset `-w` leaves them alone.

- **`-I`**, **`-Q`**\
  Send no strings with `-I`. Do not report the keys with `-Q`.

- **`-e KEY`**, **`-i KEY`**, **`-k KEY`**\
  Choose the erase, interrupt, and line kill keys, as a character or as `^X`. A key that is left out is `^H`, `^C`, or `^U`.

- **`-m [TYPE:]TERM`**\
  When `$TERM` is TYPE, or whatever it is without TYPE, use TERM instead. The first that applies counts. A question mark before TERM asks, and offers TERM.

- **`-V`**\
  Print the version.

## Related

[tset(1)](tset.md), [stty(1)](stty.md), [clear(1)](clear.md)

[Manual page](../../userland/man/pages/man1/reset.1) · [All commands](README.md)
