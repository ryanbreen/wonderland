<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/clear.1. Do not edit it by hand. -->

# clear

Erase the terminal display.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in 12 of its [13 test cases](../../userland/clear/suite).

> [!NOTE]
> **Limits:** The delays that some old terminals ask for are not sent. Where the system has no description of a terminal, clear knows the sequences of a few common ones, such as linux, xterm, screen, tmux, and vt100.

## Examples

Clear the screen, and keep what you can scroll back to.

```sh
clear -x
```

## Usage

```
clear [-x] [-T TERM]
```

Write the sequence that clears the screen of this kind of terminal, and then the one that forgets the lines that scrolled off it, where the terminal has one. Both come from the terminal's description in the terminfo database. A terminal that cannot be cleared, such as dumb, gives status 1 and no output.

TERMINFO names a directory to look in first, or holds a compiled entry itself: hex: or b64: with the entry in hexadecimal or base64, as `tic -I -Q` prints it. Each place in `TERMINFO_DIRS`, with colons between them, may do the same.

## Options

- **`-T TERM`**\
  Use the description of TERM instead of the one that `$TERM` names.

- **`-x`**\
  Leave scrollback available so earlier output can still be reviewed.

- **`-V`**\
  Print the version without clearing the display.

## Related

[tput(1)](tput.md), [reset(1)](reset.md)

[Manual page](../../userland/man/pages/man1/clear.1) · [All commands](README.md)
