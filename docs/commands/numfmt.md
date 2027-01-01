<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/numfmt.1. Do not edit it by hand. -->

# numfmt

Convert numbers between scaled units.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [24 test cases](../../userland/numfmt/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
numfmt [OPTION]... [NUMBER]...
```

Read one record per operand, or read standard input when there are no operands. Convert the first field by default. Use `--` before a negative number on the command line.

## Options

- **`--from=UNIT`**, **`--to=UNIT`**\
  Read or write decimal numbers (none), powers of 1000 (si), powers of 1024 (iec), or powers of 1024 marked with i (iec-i). On input, auto treats 1K as 1000 and 1Ki as 1024.

- **`--from-unit=N`**, **`--to-unit=N`**\
  Multiply or divide by a unit size: a number, one of the letters K, M, G, T, P, and E for a power of 1000, or both. An i after the letter makes it a power of 1024, as in 4Ki. The largest size is 18446744073709551615.

- **`--format=TEXT`**\
  Write TEXT for each number, with the number in place of its one %f. A flag ' groups the digits, 0 pads with zeros, and a width and a precision can follow, as in %010.2f. Two percent signs before the number write one. After it they stay two, as in the original.

- **`--grouping`**\
  Group the digits as the locale does. Use the flag ' instead when there is a format.

- **`--field=LIST`**\
  Convert the listed columns, numbered from one. Separate ranges with commas. For example, 2,4- selects the second column and all columns after the third.

- **`-d C`**, **`--delimiter=C`**\
  Split at C instead of blanks and turn off automatic padding.

- **`--header[=N]`**\
  Pass the first N input records through unchanged. N defaults to one.

- **`--padding=N`**\
  Reserve at least N places for each result. Use a negative width for left alignment.

- **`--suffix=TEXT`**\
  Allow trailing TEXT on input and append it to the output number.

- **`--round=METHOD`**\
  Choose from-zero (default), towards-zero, up, down, or nearest.

- **`--invalid=MODE`**\
  Abort on the first bad number (abort), report all errors and exit with status 2 (fail), report errors and succeed (warn), or silently pass invalid fields through (ignore).

- **`-z`**, **`--zero-terminated`**\
  Use NUL in place of the record newline.

- **`--help`**, **`--version`**\
  Show usage or the release.

## Limits

All digits of a number count when it is rounded, so 9.95 with `--round=down` stays 9.95. An input that is no number is printed as it was, with a suffix that it has. A width in a format is at most 1000000, and a precision at most 1000. The original loses a character of the text before the number for each pair of percent signs there that has more text behind it. Here that text stays.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. Numbers are read and written with its decimal mark alone. `--grouping` and the flag ' in a format put its marks between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

[Manual page](../../userland/man/pages/man1/numfmt.1) · [All commands](README.md)
