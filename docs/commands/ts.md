<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ts.1. Do not edit it by hand. -->

# ts

Prefix each input line with a timestamp.

Compared with **moreutils 0.69**, the version in Debian 13, in 5 of its [6 test cases](../../userland/ts/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Put the time before each line of a build.

```sh
make 2>&1 | ts '%H:%M:%S'
```

Say how long ago each line of a log was written.

```sh
tail /var/log/syslog | ts -r
```

## Usage

```
ts [-i|-s] [-m] [FORMAT]
ts -r [FORMAT]
```

FORMAT uses strftime conversions. The default is %b %d %H:%M:%S in local time, or %H:%M:%S for elapsed time. Use %.S, %.T, or %.s for microseconds. The first interval begins at startup.

## Options

- **`-r`**\
  Add nothing. Replace each date in the input by its age, such as 15m5s ago, or by the date in FORMAT. These are found, in any place of a line:

  - Dec 26 10:00:00, as in the log of a system
  - Sat, 26 Dec 2026 10:00:00 +0100, as in mail, also with the name of a zone, and also without the day of the week, the year, or the zone
  - 26/Dec/2026:10:00:00 +0100, as in the log of a web server
  - Sat Dec 26 10:00, as [last(1)](last.md) has it
  - 2026-12-26T10:00:00.5Z or 2026-12-26T10:00:00+01:00

  A date without a year is in the twelve months up to the end of this one, and one without a zone is in local time.

- **`-s`**, **`--since`**\
  Measure time from startup.

- **`-i`**, **`--increment`**\
  Measure time since the preceding line. With `-s` too, this one counts.

- **`-m`**, **`--monotonic`**\
  Use the monotonic clock.

## Limits

`-r` leaves a time in ISO 8601 with a Z but no fraction as it is, and one with neither an offset nor a fraction. The original does too. Dates in other languages than English are left as well.

A name of a file after FORMAT is refused. The original reads it, and runs it as a command if it ends in a vertical bar.

## Environment

- **`TZ`**\
  The time zone.

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names and formats of the time. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

## Exit status

0, 1 for a failure, or 255 for a wrong option.

## Notes

A letter outside ASCII in a name of a day or month is written as the locale has it. The original writes it in ISO 8859-1, whatever the character set of the locale is.

%% is a percent sign wherever it stands. The original puts microseconds into %%.S.

These differ from the `-r` of the original. A date that is none, such as Feb 30, stays, where the original writes the start of 1970. The minutes of +01:30 belong to the offset, and it leaves them in the line. A word of three letters after a date is left unless it is a zone in capital letters, and one before it, such as ERR, unless it is a day of the week. %.S, %.T, and %.s work.

## Related

[date(1)](date.md), strftime(3)

[Manual page](../../userland/man/pages/man1/ts.1) · [All commands](README.md)
