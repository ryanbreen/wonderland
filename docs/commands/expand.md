<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/expand.1. Do not edit it by hand. -->

# expand

Replace tabs with spaces at tab stops.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [14 test cases](../../userland/expand/suite).

> [!NOTE]
> **Limits:** In every locale expand counts the columns that UTF-8 text takes on a terminal, so that the text after a tab lines up. The expand of GNU Coreutils 9.7 counts each byte as a column, and puts in fewer spaces after accented or East Asian text.

## Examples

Turn tabs into spaces, with a stop after every four columns.

```sh
expand -t 4 source
```

## Usage

```
expand [-i] [-t LIST] [FILE]...
```

Move to the next stop with spaces for every tab in a file or standard input. Default stops are eight columns apart.

## Options

- **`-i`**, **`--initial`**\
  Leave tabs after the first nonblank unchanged.

- **`-t LIST`**\
  Give one spacing or a list of increasing stops. End with /N to continue at multiples of N or +N to measure from the last stop.

## Related

[unexpand(1)](unexpand.md)

[Manual page](../../userland/man/pages/man1/expand.1) · [All commands](README.md)
