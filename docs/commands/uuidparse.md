<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/uuidparse.1. Do not edit it by hand. -->

# uuidparse

Inspect UUID variants, generation methods, and timestamps.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [4 test cases](../../userland/uuidparse/suite).

## Usage

```
uuidparse [OPTION]... [UUID]...
```

Read space-separated values from standard input when no operands are given. Invalid values retain their input spelling. Versions 1, 6, and 7 include a time, shown in the local time zone.

## Options

- **`-n`**, **`--noheadings`**\
  Omit column titles.

- **`-o`**, **`--output LIST`**\
  Select UUID, VARIANT, TYPE, or TIME in comma-separated order.

- **`-r`**, **`--raw`**\
  Separate fields with a single space and escape whitespace.

[Manual page](../../userland/man/pages/man1/uuidparse.1) · [All commands](README.md)
