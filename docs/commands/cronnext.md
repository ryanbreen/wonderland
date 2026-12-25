<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cronnext.1. Do not edit it by hand. -->

# cronnext

Find scheduled job times.

Compared with **cronie 1.7.2**, the version in Debian 13, in all of its [19 test cases](../../userland/cronnext/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
cronnext [-sa] [-i USERS] [-e USERS] [-t START] [-q END] [-j TEXT] [-lcf]
         [TABLE ...]
```

Print the time of the first job as `next:`, a space, and seconds since the epoch. Exit with status 1 if no job matches. Named tables replace installed schedules unless requested together. The owner of an installed personal table is its user, and the owner of a named table is its name as given. A line with a mistake, a last line without a newline, and an `@reboot` entry are left out. A table that cannot be read is named on standard error, and the others still count.

## Options

- **`-t START`**\
  Start at START, in epoch seconds, or the next whole minute. The default is now.

- **`-q END`**\
  Include times through END, in epoch seconds.

- **`-j TEXT`**\
  Require this byte sequence in the command.

- **`-i USERS`**, **`-e USERS`**\
  Include or exclude comma-separated owners. Use \*system\* for system tables.

- **`-s`**\
  Exclude installed system tables.

- **`-a`**\
  Also read installed tables.

- **`-l`**\
  After the time, list the jobs tied for it, under nextjobs.

- **`-c`**\
  List each table with its jobs, the last line first, and the first time of each. With `-f`, list every time.

- **`-f`**\
  List all occurrences through the end time, which `-q` must give.

## Limits

The entries of a listing have the forms of cronie 1.7.2: the user, the command as its line gives it, which fields start with an asterisk, a delay that is always 0, and the time as a number and as a date. Searches stop after eight years without a match. A `CRON_TZ` assignment sets the time zone of the entries below it, as it does for crond, and cronie's cronnext ignores it. A leading minus sign and a random value with \~, which cronie accepts in a table, are mistakes here.

## Related

crontab(5), [crond(8)](crond.md)

[Manual page](../../userland/man/pages/man1/cronnext.1) · [All commands](README.md)
