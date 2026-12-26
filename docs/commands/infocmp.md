<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/infocmp.1. Do not edit it by hand. -->

# infocmp

Inspect compiled terminal descriptions.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [10 test cases](../../userland/infocmp/suite).

## Usage

```
infocmp [-01CIx] [-A dir] [-B dir] [name ...]
```

Read a compiled term(5) entry and print its capabilities. With no name, consult TERM. With two names, compare their capabilities. Use `-A` for the first directory and `-B` for the remaining lookups.

Use `-1` for one capability per line, `-C` for termcap, `-I` for terminfo, and `-x` to include extensions. Use `-d` for differences, `-c` for shared values, or `-n` for absent capabilities.

TERMINFO names a directory to look in first, or holds a compiled entry itself: hex: or b64: with the entry in hexadecimal or base64, as `tic -I -Q` prints it.

[Manual page](../../userland/man/pages/man1/infocmp.1) · [All commands](README.md)
