<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/infotocap.1. Do not edit it by hand. -->

# infotocap

Translate terminfo into termcap.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [4 test cases](../../userland/infotocap/suite).

> [!NOTE]
> **What's missing:** The options `-a`, `-f`, `-g`, `-G`, `-R`, `-t`, `-v`, and `-W`.

## Usage

```
infotocap [-1x] [-e names] [-wN] source
```

Read a terminfo description and print the corresponding termcap fields. Use a lone dash for standard input. Use `-1` to separate fields onto lines, `-wN` to set the output width, and `-e` to select names from a comma-separated list. The converter uses the same parser as [tic(1)](tic.md).

[Manual page](../../userland/man/pages/man1/infotocap.1) · [All commands](README.md)
