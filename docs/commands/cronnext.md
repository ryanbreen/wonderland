<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cronnext.1. Do not edit it by hand. -->

# cronnext

Find scheduled job times.

Compared with **cronie 1.7.2**, the version in Debian 13, in all of its [20 test cases](../../userland/cronnext/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Say when the next job runs, as a date:

```
  date -d @$(cronnext | cut -d' ' -f2)
```

List what runs in the next day:

```
  cronnext -f -q $(($(date +%s) + 86400))
```

Check the times of a table before you install it:

```
  cronnext -c my-table
```

## Usage

```
cronnext [-sa] [-i USERS] [-e USERS] [-t START] [-q END] [-j TEXT] [-lcf]
         [TABLE ...]
```

Print the time of the first job as `next:`, a space, and seconds since the epoch. Exit with status 1 if no job matches. Without a TABLE, the installed ones count: `/etc/crontab`, the files in `/etc/cron.d`, and the personal ones in `/var/spool/cron/crontabs` of accounts that exist. Files whose name starts with a period or a number sign, or ends with a tilde, `.rpmorig`, `.rpmnew`, `.rpmsave`, or one of the ends that [crond(8)](crond.md) lists for dpkg, are left out, as crond leaves them out.

The owner of an installed personal table is its user. A named TABLE is read as a personal one, wherever it is, and its owner is its name as given.

A line with a mistake, a last line without a newline, and an `@reboot` entry are left out. A table that cannot be read, or that crond would refuse for its owner, mode, or links, is named on standard error, and the others still count. A step that is longer than its field gets a warning.

Two forms of cronie's tables are read besides those of [crontab(1)](crontab.md). A\~B in a field stands for one value of the range, picked at random at each run, and either number may be left out. A minus sign before a line, which keeps the job out of cronie's log, shows as `DONT_LOG`. In the table of an account other than root it is a mistake.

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
  Leave out `/etc/crontab` and `/etc/cron.d`.

- **`-a`**\
  Read the installed tables too when a TABLE is named.

- **`-l`**\
  After the time, list the jobs tied for it, under nextjobs.

- **`-c`**\
  List each table with its jobs, the last line first, and the first time of each. With `-f`, list every time.

- **`-f`**\
  List all occurrences through the end time, which `-q` must give.

## Limits

The entries of a listing have the forms of cronie 1.7.2: the user, the command as its line gives it, which fields start with an asterisk, a delay that is always 0, and the time as a number and as a date. Installed tables are listed in the order of their names. On a terminal, a control character in a table is shown as an escape such as \\033, so that nobody's table can send commands to the terminal of root. In a file or a pipe it stays as it is.

Searches stop after eight years without a match.

Four answers differ from cronie's, whose cronnext does not follow the daemon in the first three. A `CRON_TZ` assignment sets the time zone of the entries below it. When a day field is a step after an asterisk, such as \*/2, both day fields must match. After a change of the clock, a job of a later month is not an hour late. And a job whose command starts with a minus sign, such as `"5 4 * * * -b"` or `"@hourly -c"`, counts, while cronie's takes the line for a mistake.

[cron(8)](cron.md) and [crontab(1)](crontab.md) refuse a table with A\~B or a minus sign before a line, and cron reads only the files in `/etc/cron.d` whose names have no period. [crond(8)](crond.md) takes them all.

## Related

crontab(5), [crond(8)](crond.md)

[Manual page](../../userland/man/pages/man1/cronnext.1) · [All commands](README.md)
