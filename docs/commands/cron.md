<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/cron.8. Do not edit it by hand. -->

# cron

Run scheduled commands.

Compared with **cron 3.0pl1**, the version in Debian 13, in 2 of its [4 test cases](../../userland/cron/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This command has had no outside audit.

**On this page:** [Usage](#usage) · [Options](#options) · [Files](#files) · [Full disk](#full-disk) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Usage

```
cron [-f] [-l] [-L MASK] [-n FQDN] [-iP] [--spool DIR --once]
cron -N
```

Read the tables, run their `@reboot` entries once after each start of the system, and then check every minute which commands are due. The tables are the personal ones in `/var/spool/cron/crontabs`, the system table `/etc/crontab`, and the files in `/etc/cron.d`. A line of a system table names an account between the time and the command. [crontab(1)](crontab.md) describes the times.

A table is read again within a minute of a change. A table with a wrong line is logged and ignored as a whole.

Each command runs with its account's IDs and groups, in its home folder, under SHELL or `/bin/sh`. The environment holds HOME, LOGNAME, PATH, SHELL, and the assignments that come before the line. PATH is `/usr/bin:/bin` at first.

On a Linux or Breenix system with rules in [pam.d(5)](pam.d.5.md), those of the service cron are asked before a command runs. If they refuse the account, the command does not run, and the log says why. They need no password. Then they open a session, which is closed after the command. The groups, the limits, the umask, and the variables that the modules set are for the command, so with Debian's own rules `/etc/environment` and `/etc/security/limits.conf` count. SHELL, HOME, PATH, and LOGNAME stay as above, and what the table sets wins.

What a command prints is mailed to the address in MAILTO, or to the account when MAILTO is not set. An empty MAILTO sends nothing, and neither does an address that [crontab(1)](crontab.md) refuses, which the log names. MAILFROM sets the sender, and `CONTENT_TYPE` and `CONTENT_TRANSFER_ENCODING` describe the text. The mail goes through `/usr/sbin/sendmail`. Without that program, the output is dropped and the log says so.

A command that falls in an hour that the clock skips runs right after it, and one that falls in an hour that comes twice runs once.

## Options

- **`-f`**\
  Stay in the foreground.

- **`-l`**\
  Take the names that the Linux Standard Base allows for files in `/etc/cron.d`. Without this option a name holds letters, digits, underscores, and hyphens, and other files are ignored.

- **`-L MASK`**\
  Log the sum of 1 for each start, 2 for each end, 4 for each failure, and 8 for process IDs. The default is 1. With 4, the subject of a mail about a failed command ends in (failed).

- **`-n FQDN`**\
  Use this host name in the subject of each mail.

- **`-N`**\
  Run every command of every table now, whatever its time, and exit.

- **`-i`**\
  Use polling, the native scheduling mode.

- **`-P`**\
  Inherit PATH unless the table supplies its own value.

- **`--spool DIR`**\
  Read the private table DIR/crontab as the caller, and nothing else. In the background, a relative DIR keeps the daemon in the folder it was started in.

- **`--once`**\
  With `--spool`, run the startup entries, wait for them, and exit.

## Files

- **`/etc/crontab`**, **`/etc/cron.d`**\
  System tables. Each file belongs to root, has one link, and cannot be written by its group or others. A symbolic link of root's to such a file is followed.

- **`/var/spool/cron/crontabs`**\
  One table for each account. The folder belongs to root and is closed to others. It is mode 0700, or mode 1730 with a group for [crontab(1)](crontab.md). Each table belongs to root or to its account, and is mode 0600 with one link.

- **`/etc/pam.d/cron`**\
  The rules, if this system has any. See [pam.d(5)](pam.d.5.md).

- **`/run/crond.pid`**\
  The process ID, locked by the running daemon. It locks the folder `/var/spool/cron` too, so that no second daemon runs when a full disk has no room for this file.

- **`/run/crond.reboot`**\
  Shows that every `@reboot` entry has started since the system did.

- **`/run/crond.starting`**\
  Which `@reboot` entries have started and which tables are still to be read, until the first check at which nothing is left.

## Full disk

Nothing that cannot be written ends the daemon or keeps a job from running, so a job that empties a log does its work. The log tells of each of the files in `/run` that cannot be written once, and again when that changes. They are written as soon as there is room, within a minute. Until then a daemon that starts again starts the `@reboot` entries again. The output of a job is lost as far as there is no room for it in `/tmp`, and the log says so.

## Limits

A folder or a table that cannot be read is logged, and the jobs of the others run. It is tried again every minute, and so its `@reboot` entries run once when it can be read. The start of each such entry is noted just before it. A daemon that starts again before all of them have started goes on with the rest, and no entry starts twice. One is lost only if the system or the daemon ends between the note and the start. The reference makes its mark before the first entry starts, so an entry that it could not read or start then is left out until the next start of the system.

The debugging option `-x` of the reference is refused. SELinux contexts are not set. Without rules in [pam.d(5)](pam.d.5.md), a command has umask 022, `/etc/environment` does not count, and `/etc/security/limits.conf` counts all the same, but for the number of logins.

The commands of one table that are due in the same minute for the same account share one session of the modules. With the reference each has its own.

A line that the reference accepts but never runs as written makes its table wrong here: a day of the week over 7, a question mark, a tilde, an empty list item, and a missing command. A range that runs backward, and a step after a single number, match nothing in both.

## Where it works

On macOS the daemon runs as root beside Apple's own. It does not read Apple's tables in `/usr/lib/cron/tabs`. macOS lets nobody make `/etc/crontab`, so put system tables into `/etc/cron.d`. The folder `/var/spool/cron/crontabs` of the personal tables does not exist there at first: root makes it with mode 0700. macOS and FreeBSD keep nothing in `/run`, so there the `@reboot` entries run each time the daemon starts, and not once for each start of the system. Messages go to syslog(3), and log(1) shows them.

## Related

[crontab(1)](crontab.md), [at(1)](at.md), [mail(1)](mail.md), [anacron(8)](anacron.md), [pam.d(5)](pam.d.5.md), [pam\_modules(8)](pam_modules.md)

[Manual page](../../userland/man/pages/man8/cron.8) · [All commands](README.md)
