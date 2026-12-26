<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cal.1. Do not edit it by hand. -->

# cal

Print the calendar of a month or a year.

Compared with **ncal 12.1.8+b1**, the version in Debian 13, in 21 of its [29 test cases](../../userland/cal/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [More options](#more-options) · [Limits](#limits) · [Exit status](#exit-status) · [Related](#related)

## Examples

Show March of this year, and the two months after it.

```sh
cal -m 3 -A 2
```

Show this month with numbers of weeks that start on Monday, and today marked.

```sh
cal -w -M --color
```

## Usage

```
cal [-13jyC] [-A MONTHS] [-B MONTHS] [-d YYYY-MM] [[MONTH] YEAR]
cal [-13jyC] [-A MONTHS] [-B MONTHS] [-d YYYY-MM] -m MONTH [YEAR]
```

Print the calendar of this month. A YEAR alone, from 1 to 9999, prints the whole year, so `cal 3` is the year 3, and `cal -m 3` is March of this year. A MONTH is a number or a name, in the language of the user or in English. A name can be cut after its short form, as in `sept`.

Debian 13 has its cal in the package ncal. This one prints the same, and takes the same options. It adds the options of util-linux's cal that mean nothing else there. `-m` is not one of those: it chooses a month here, and `-M` starts weeks on Monday.

Names of months and days are those of `LC_TIME`. As in Debian's cal, weeks start on Sunday in every language, and September 2, 1752, is followed by September 14, when Britain and its colonies took the Gregorian calendar.

## Options

When several of `-1`, `-3`, `-y`, `-n`, and `-Y` are given, the last one counts.

- **`-1`**, **`--one`**\
  Print one month, as without an option.

- **`-3`**, **`--three`**\
  Print the month before and the month after too.

- **`-y`**, **`--year`**\
  Print the whole year.

- **`-m MONTH`**\
  Print this month of the current year, or of YEAR. With the letter f after its number, as in 5f, it is the next May that comes, and with p it is the last one.

- **`-A MONTHS`**\
  Print as many months more after the others. A negative number takes months away.

- **`-B MONTHS`**\
  Print as many months more before the others.

- **`-d YYYY-MM`**\
  Take this month for the current one, and its year for the current year.

- **`-j`**, **`--julian`**\
  Number the days from January 1.

- **`-C`**\
  Change nothing, as in Debian's cal, where it chooses this layout for ncal.

## More options

Debian's cal refuses these.

- **`-n N`**, **`--months=N`**\
  Print N months from the month on.

- **`-Y`**, **`--twelve`**\
  Print twelve months from the month on.

- **`-S`**, **`--span`**\
  With `-n` or `-Y`, put the month in the middle.

- **`-M`**, **`--monday`**; **`-s`**, **`--sunday`**; **`-t`**, **`--saturday`**\
  Start weeks on this day.

- **`-w`**, **`--week`**\
  Print the number of each week before it. In weeks from Monday it is that of ISO 8601. In others, January 1 is in the first week.

- **`-c N`**, **`--columns=N`**\
  Print N months in a row. The default is 3, and 2 with `-j`.

- **`--color[=WHEN]`**\
  Mark today: always, never, or, when WHEN is auto or missing, on a terminal. Without this option nothing is marked, as in Debian's cal.

- **`--reform=RULE`**, **`--iso`**\
  Change the calendar by RULE: 1752, julian for never, or gregorian or iso for the Gregorian one in all years. `--iso` is short for the last.

- **`-h`**, **`--help`**; **`-V`**, **`--version`**\
  Print a summary of the options, or the version.

A single operand can also be the name of a month of this year, or of that of `-d`, a date such as 2024-03-05, or the word tomorrow, and a DAY can stand before MONTH and YEAR.

## Limits

The layout and the options of ncal are not here: a week in a column, the date of Easter (`-e` and `-o`), the reform of other countries (`-s` COUNTRY and `-p`), and `-b`, `-H`, `-J`, `-N`, and `-W`. Debian's cal refuses every one of these too. `-v`, and a number after `-w`, both of util-linux's cal, are refused. There is no calendar before the year 0: `cal -B 30 1 1` is refused with status 64, where Debian's cal prints those months too, with a question mark for each name, and exits with 0.

Characters that take two columns or none, as in Japanese or Thai, count as what they take here, so names stand over the middle of their months. In Debian's cal they move to a side. In Azerbaijani, the capital of i has no dot here, as in Iyun, and has one there.

A month whose name is too long for its column, as in Somali, is printed here, and left out there.

## Exit status

0 on success, 64 for a wrong option or operand, and 1 for any other failure.

## Related

[date(1)](date.md)

[Manual page](../../userland/man/pages/man1/cal.1) · [All commands](README.md)
