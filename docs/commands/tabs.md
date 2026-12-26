<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tabs.1. Do not edit it by hand. -->

# tabs

Set hardware tab stops.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [10 test cases](../../userland/tabs/suite).

## Usage

```
tabs [-dn] [-T type] [-interval | list]
```

Send the tab controls from the selected terminal description to standard output. An interval starts at column one and repeats up to the right margin. The default interval is eight. Use `-0` to clear the stops.

A list gives increasing column numbers separated by commas or spaces. A leading plus adds to the previous column. Use `-d` for a ruler, `-n` to avoid changing stops, and `-T` to override TERM.

TERMINFO names a directory to look in first, or holds a compiled entry itself: hex: or b64: with the entry in hexadecimal or base64, as `tic -I -Q` prints it. Each place in `TERMINFO_DIRS`, with colons between them, may do the same.

[Manual page](../../userland/man/pages/man1/tabs.1) · [All commands](README.md)
