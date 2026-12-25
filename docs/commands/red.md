<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/red.1. Do not edit it by hand. -->

# red

Edit lines in restricted mode.

Compared with **GNU ed 1.21.1**, the version in Debian 13, in all of its [3 test cases](../../userland/red/suite).

## Usage

```
red [OPTION]... [FILE]
```

Use ed commands without shell escapes or pathnames containing a slash. The restriction applies from startup. Use `-s` for scripts, `-p` TEXT for a prompt, and `-v` for explanations. See [ed(1)](ed.md) for the editing language and the remaining options.

## Options

```
-E, --extended-regexp
-G, --traditional
-l, --loose-exit-status
-p ARG, --prompt ARG
-q, --quiet, --silent
-r, --restricted
-s, --script
-v, --verbose
--strip-trailing-cr
--unsafe-names
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man1/red.1) · [All commands](README.md)
