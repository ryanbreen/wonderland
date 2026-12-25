<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/date.1. Do not edit it by hand. -->

# date

Format a date or set the system clock.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 54 of its [56 test cases](../../userland/date/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Print yesterday's date and time in UTC.

```sh
date -u -d yesterday '+%F %T'
```

Put today's date into the name of a file.

```sh
tar -czf "backup-$(date +%F).tar.gz" project
```

Turn seconds since 1970 into a date.

```sh
date -d @1700000000
```

## Usage

```
date [OPTION]... [+FORMAT]
```

Display the current instant by default. Begin a custom format with +. Use %F for the date, %T for the time, %N for nanoseconds, %:z for the offset and %s for epoch seconds.

## Options

- **`-d WHEN`**, **`--date=WHEN`**, **`-f FILE`**, **`-r FILE`**\
  Parse a calendar expression, a relative time or an epoch count prefixed with @, such as `@0`. Use `-f` for one expression per line or `-r` for a file's modification time.

- **`-u`**, **`-I[UNIT]`**, **`-R`**, **`--rfc-3339=UNIT`**\
  Use UTC, ISO format, an email date or an RFC timestamp. ISO precision ranges from date to ns. `--rfc-2822` and `--rfc-822` also select email dates. `--uct` and `--universal` also select UTC.

- **`-s WHEN`**\
  Set the clock with privilege. The numeric form MMDDhhmm\[\[CC]YY]\[.ss] also sets it.

- **`--debug`**, **`--resolution`**\
  Explain input parsing or print the clock resolution. The explanation goes to standard error: each part of a date as it was read, the time zone and where it comes from, the time that relative words start at, what they move it to, and warnings about a date that may not be the one that was meant.

## Environment

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names of days and months, of the formats %c, %x, %X, %r, and %p, and of the output without a format. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

%E before C, c, X, x, Y, or y asks for the era of the locale, and %O before a number for its own digits.

## Limits

A T after a date starts the time, as in 20250601T12:00. The original does so only after a date of the form 2025-06-01. After another one it takes the T for the military zone, seven hours behind UTC. So date refuses 20250601T1200, where the time has no colon.

A count with a sign can end in ago or hence right after a number or a zone, as in 2024-01-10 16 +2 days ago. The original refuses that.

%^ and %# change the case of ASCII letters alone. The original also changes others in a locale of ISO 8859, but not in one of UTF-8, and leaves an i as it is in Turkish.

`--debug` names what it stopped at in an expression that it cannot read, and it can be another word than the one that the original names. When a count is out of range it says no more than that the date is invalid, where the original names a line of its source.

## Related

[touch(1)](touch.md), [hwclock(8)](hwclock.md)

[Manual page](../../userland/man/pages/man1/date.1) · [All commands](README.md)
