<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/seq.1. Do not edit it by hand. -->

# seq

Print an arithmetic sequence.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [34 test cases](../../userland/seq/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Count from 3 to 11 in steps of 2, with zeros so that all have the same width.

```sh
seq -w 3 2 11
```

## Usage

```
seq [OPTION]... [FIRST [STEP]] LAST
```

Start at FIRST and add STEP until passing LAST. Both defaults are one. Use a negative step to descend. A zero step fails.

## Options

- **`-s TEXT`**\
  Place TEXT between numbers in place of newlines.

- **`-w`**, **`-f FORMAT`**\
  Pad with zeros to a common width or supply a format with one floating point conversion. These choices conflict.

## Limits

Numbers have the precision of a double, about 16 digits. The original's have more on many machines. So a format with more digits, such as %.17g, shows others than the original, and the last number can be missing there: with it, seq 0.1 0.1 0.3 prints two numbers, and the original three. A format with few digits can differ too, where a sum lies halfway between two results: seq `-f` %0.6G `-901.557` 7.803 1530 prints 1002.38, and the original 1002.37.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. Its decimal mark is that of the output. A number on the command line can have this mark or a point. The flag ' in the format of `-f` puts the marks of the locale between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Related

[shuf(1)](shuf.md)

[Manual page](../../userland/man/pages/man1/seq.1) · [All commands](README.md)
