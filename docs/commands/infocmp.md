<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/infocmp.1. Do not edit it by hand. -->

# infocmp

Inspect compiled terminal descriptions.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [11 test cases](../../userland/infocmp/suite).

> [!NOTE]
> **What's missing:** Descriptions as C source (`-e`, `-E`), comparing files (`-F`), and 17 other options. [Limits](#limits) has more.

## Usage

```
infocmp [-01CIx] [-A dir] [-B dir] [name ...]
```

Read a compiled term(5) entry and print its capabilities. With no name, consult TERM. With two names, compare their capabilities. Use `-A` for the first directory and `-B` for the remaining lookups.

Use `-1` for one capability per line, `-C` for termcap, `-I` for terminfo, and `-x` to include extensions. Use `-d` for differences, `-c` for shared values, or `-n` for absent capabilities.

TERMINFO names a directory to look in first, or holds a compiled entry itself: hex: or b64: with the entry in hexadecimal or base64, as `tic -I -Q` prints it. Each place in `TERMINFO_DIRS`, with colons between them, may do the same.

## Limits

The options `-a`, `-e`, `-E`, `-f`, `-F`, `-g`, `-G`, `-i`, `-K`, `-l`, `-p`, `-Q`, `-r`, `-R`, `-t`, `-T`, `-u`, `-U`, `-v`, and `-W` are refused. `infotocap -I` reads what infocmp prints, and takes many of them.

`-I` and `-sl` sort by the terminfo names here; the reference sorts by the long names, and then also prints what only termcap had, such as OTbs. `-sc` sorts by the terminfo names too, not by those of termcap.

When two terminals are compared, `-c` and `-n` print both values, where the reference prints one or none, and `-d` can differ too.

`-C` does not always say in a comment what was left out for its size, as the reference does.

With `-L`, a backslash is printed twice, as in the source; the reference prints one, which reads back as something else.

The `-D` list names every directory that would be looked in, also those that do not exist. The reference's list differs.

Every description in `TERMINFO_DIRS` is read; the reference reads only the first.

[Manual page](../../userland/man/pages/man1/infocmp.1) · [All commands](README.md)
