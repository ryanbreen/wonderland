<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/captoinfo.1. Do not edit it by hand. -->

# captoinfo

Translate termcap into terminfo.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [4 test cases](../../userland/captoinfo/suite).

> [!NOTE]
> **What's missing:** The options `-a`, `-f`, `-g`, `-G`, `-R`, `-t`, `-v`, and `-W`.

## Usage

```
captoinfo [-1x] [-e names] [-wN] source
```

Read a termcap description and print the corresponding terminfo fields. Use a lone dash for standard input. Use `-1` to separate fields onto lines, `-wN` to set the output width, and `-e` to select names from a comma-separated list. The converter uses the same parser as [tic(1)](tic.md).

[Manual page](../../userland/man/pages/man1/captoinfo.1) · [All commands](README.md)
