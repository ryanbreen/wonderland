<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tic.1. Do not edit it by hand. -->

# tic

Compile terminal descriptions.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [9 test cases](../../userland/tic/suite).

> [!NOTE]
> **What's missing:** The options `-a`, `-f`, `-g`, `-G`, `-R`, `-t`, `-v`, and `-W`.

## Usage

```
tic [-cIx] [-o directory] [-e names] source
```

Compile entries to term(5) files in a directory selected with `-o` or TERMINFO. The personal fallback is `.terminfo` under HOME. Read standard input for a source named with a lone dash.

Use `-c` to check without installing, `-I` to print terminfo, or `-C` to print termcap. Use `-x` for additional named capabilities, `-1` for one field per line, and `-e` for a comma-separated list of entries. Resolve use references before installing.

[Manual page](../../userland/man/pages/man1/tic.1) · [All commands](README.md)
