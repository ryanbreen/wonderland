<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cal.1. Do not edit it by hand. -->

# cal

Print monthly or yearly calendars.

Compared with **util-linux 2.41.6** in all of its [9 test cases](../../userland/cal/suite).

> [!NOTE]
> **What's missing:** Marking today, names of months and days in other languages, and the options `-A`, `-B`, and `-m MONTH` of Debian's `cal`.

## Examples

Show February 2028 with the month before and the month after, in weeks that start on Monday.

```sh
cal -3 -m 2 2028
```

## Usage

```
cal [OPTION]... [[DAY] MONTH] [YEAR]
```

With no date use the current month. A year alone selects that year. Give a month and year to focus on a particular month.

## Options

- **`-1`**, **`-3`**, **`-n N`**, **`-S`**\
  Print one, three or N months. Use `-S` to center the span.

- **`-y`**, **`-Y`**, **`-c N`**\
  Show a calendar year, twelve consecutive months or set the number of columns.

- **`-m`**, **`-s`**, **`-t`**, **`-j`**\
  Start weeks on Monday, Sunday or Saturday. With `-j` count days from the start of the year.

- **`--reform=RULE`**, **`--iso`**\
  Use the 1752 transition, julian or gregorian rules. `--iso` selects Gregorian dates throughout.

## Related

[date(1)](date.md)

[Manual page](../../userland/man/pages/man1/cal.1) · [All commands](README.md)
