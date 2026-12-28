<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ac.1. Do not edit it by hand. -->

# ac

Total the time users were logged in.

Compared with **GNU Accounting Utilities 6.6.4**, the version in Debian 13, in all of its [31 test cases](../../userland/ac/suite).

[Where it works](#where-it-works) says how the systems differ.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Notes](#notes) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show how long each user was logged in.

```sh
ac -p
```

Show alice's time for each day, from an older login file.

```sh
ac -d --file /var/log/wtmp.1 alice
```

## Usage

```
ac [options] [user...]
```

Print how many hours users were logged in, from the login and logout records of `/var/log/wtmp` (utmp(5)). The total is for all users, or for each *user* named.

A session ends at its logout, at a shutdown, or at run level 0 or 6. One that is still open counts up to now. When the clock was set, and the records show the old time and the new, the change does not count.

The records can leave a session without an end, because the system restarted, the terminal was used again, or the time jumped. Its time is then left out, unless an option below says otherwise, except for what was already counted at a midnight. When the records go on to a later day without a jump, open sessions are counted up to the first midnight between. Later midnights, after days with no records, count only with `-d` and `-a`.

For a login at 22:00 and a restart at 02:00 the next day, ac counts 2 hours, or 4 with `--reboots`. When the restart is a day later, with no records between, ac still counts 2 hours, or 26 with `-d` and `-a`, or 28 with `--reboots`.

## Options

- **`-d`**, **`--daily-totals`**\
  Print a total for each day. A session over midnight is divided between the days.

- **`-p`**, **`--individual-totals`**\
  Print a total for each user, in the order of the reference's table, which is not sorted.

- **`-f`**, **`--file file`**\
  Read this file. When the option is repeated, the files are read in turn as one history.

- **`-a`**, **`--all-days`**\
  With `-d`, keep each day's time apart. Without it, the time of days with no records is counted with the next day that has some.

- **`-y`**, **`--print-year`**\
  Print the year in dates.

- **`-z`**, **`--print-zeros`**\
  Print totals that are zero, which are left out otherwise, except the last.

- **`--complain`**\
  Report the problems found in the records.

- **`--reboots`**\
  Count a session up to a reboot with no logout before it.

- **`--supplants`**\
  Count a session up to the next login on its terminal when there is no logout between.

- **`--timewarps`**\
  When the records jump in time, count open sessions up to the end of the day.

- **`--compatibility`**\
  The three options above.

- **`--tw-leniency seconds`**\
  Let a record be this much older than the one before it. The default is 60.

- **`--tw-suspicious seconds`**\
  Take a longer gap than this for a jump in time. The default is 31536000, a year.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0, or 1 when an option is refused, a session would count for less than no time, or the output cannot be written. A file that cannot be read is reported and passed over.

## Notes

Days begin at midnight in the zone that TZ names.

## Where it works

FreeBSD keeps its log in `/var/log/utx.log`, and ac reads that. Name the older logs first, as in `-f` `/var/log/utx.log.0` `-f` `/var/log/utx.log`, to count a session that began in one and ended in the next. A session without a terminal counts too.

## Related

[dump-utmp(8)](dump-utmp.md), [last(1)](last.md), utmp(5)

[Manual page](../../userland/man/pages/man1/ac.1) · [All commands](README.md)
