<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/at.1. Do not edit it by hand. -->

# at

Run commands once, at a later time.

Compared with **at 3.2.5**, the version in Debian 13, in 21 of its [26 test cases](../../userland/at/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only a folder of your own (`--spool`) · FreeBSD: only a folder of your own (`--spool`) · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.
>
> On Breenix it is set-group-ID for the group daemon, which serves only to put a file into the folder of jobs. The file belongs to the caller, so the kernel says whose job it is. The files that the caller names are opened with the caller's own rights. A job runs as its owner, and never with more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Times](#times) · [Files](#files) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Save a list of files at 4 in the afternoon, three days from now.

```sh
echo 'ls -l > list.txt' | at 4pm + 3 days
```

Run a script of yours tomorrow at noon.

```sh
at -f backup.sh noon tomorrow
```

Show what job 7 will do, and then remove it.

```sh
at -c 7
atrm 7
```

## Usage

```
at [-q QUEUE] [-f FILE] [-u USER] [-mMv] TIME...
at [-q QUEUE] [-f FILE] [-u USER] [-mMv] -t [[CC]YY]MMDDhhmm[.ss]
at -c JOB...
at -d JOB...
at -l [-q QUEUE] [-o FORMAT] [JOB...]
at -b
```

Read commands from standard input until its end, and keep them as a job. At TIME, [atd(8)](atd.md) runs the job with `/bin/sh`. On a terminal, each line follows the prompt at>, and `Ctrl-D` on an empty line ends the job. The number of the job and its time are printed on standard error.

The job runs with the environment, the folder, and the umask that at was started with. TERM, DISPLAY, UID, EUID, GROUPS, SHELLOPTS, `BASH_VERSINFO`, `_`, and the variables that begin with `LD_` are left out, and so is a name that the shell cannot have. When the folder is gone, the job does not run its commands. Where at is installed with rights of its own, TMPDIR, TZDIR, LOCPATH, NLSPATH, and the other variables that steer a loader or a library are left out too.

What the job prints is mailed to its owner, and [mail(1)](mail.md) reads it. Without output there is no mail.

A time that passes while the system is off is not lost: the job runs when [atd(8)](atd.md) starts again.

## Options

- **`-f FILE`**\
  Read the commands from FILE.

- **`-q QUEUE`**\
  Put the job into a queue, which is one letter. Without this option it is a, and b for batch. Each later letter gives up more of the processor to other programs. A capital letter makes a job that waits, from its time on, until the system has little to do, as with [batch(1)](batch.md).

- **`-m`**\
  Send mail also when the job printed nothing.

- **`-M`**\
  Send no mail.

- **`-u USER`**\
  Send the mail to USER. The job still runs as the caller.

- **`-v`**\
  Show the time of the job before the commands are read.

- **`-t TIME`**\
  Take the time in digits.

- **`-c`**\
  Print jobs in full, with the environment that they start with.

- **`-d`**, **`-r`**\
  Remove jobs, as [atrm(1)](atrm.md) does.

- **`-l`**\
  List jobs, as [atq(1)](atq.md) does, with its option `-o`.

- **`-b`**\
  Work as [batch(1)](batch.md).

- **`--spool DIR`**\
  Use DIR in place of the system's jobs, without any right. It is a folder of yours with mode 0700. [atd(8)](atd.md) has the same option.

- **`-h`**, **`--help`**\
  Show the usage.

- **`-V`**, **`--version`**\
  Show the version.

## Times

A TIME has a time of day, a day, or both, in this order. A step can follow. The words can stand in one argument or in several, in capitals or not.

- **`Time of day`**\
  16:00, 1600, 4pm, 4:30 pm, noon, midnight, teatime (4 pm), or now. A time that has passed today is one of tomorrow, unless a day is given.

- **`Day`**\
  today, tomorrow, a day of the week (friday, fri), Jul 31, July 31, 2027, 31 Jul 2027, 2027-07-31, 07/31/27, 31.07.27, 073127, or 07312027.

- **`Step`**\
  \+ 3 days, or `-` 1 hour. Next week, next month, and next friday can stand in the place of the day. The units are minutes, hours, days, weeks, months, and years. A step of minutes or hours counts time that goes by, also over a change of the clock. The others keep the time of day.

With `-t`, the time is only digits: month, day, hour, and minute, with the year before them and the seconds after a period where they are wanted. The job starts with the minute, whatever the seconds say. Such a time in the past runs at once.

Every other time in the past is refused.

## Files

- **`/etc/at.allow`**, **`/etc/at.deny`**\
  Who may use at, batch, atq, and atrm. See [at.allow(5)](at.allow.5.md).

- **`/var/spool/cron/atjobs`**\
  The jobs. The folder belongs to root and the group daemon, with mode 1770.

## Exit status

0 when the work is done, and 1 for an error, such as a time that is not understood.

## Limits

A step with `-` that leads to an earlier day than today is refused. The original prints the version on standard error, and here it goes to standard output. A time with `-b` is an error.

Where the original's program and its manual differ, this command does what the program does: a time in the past is refused, except with `-t`. The manual also names `-o` for at `-l`, which the program refuses, and this one takes it.

The mail goes to the owner of the job, whatever LOGNAME says. `-u` chooses another account.

A time that the clock skips when summer time begins counts as the same time an hour later. When it ends, one hour comes twice. In the second one, a time that is still to come is one of that hour, which the original does not do.

A job has at most 16 MiB. All jobs of one user that wait or run are at most 1000, with 64 MiB together. Root has no such bound.

Limits of resources that a login sets do not follow the job. It has those of [atd(8)](atd.md), or those that the rules of [pam.d(5)](pam.d.5.md) set for the service atd.

## Where it works

macOS and FreeBSD keep the jobs of their own at in another folder. Use this one there with `--spool`, and [atd(8)](atd.md) with the same folder.

## Related

[batch(1)](batch.md), [atq(1)](atq.md), [atrm(1)](atrm.md), [mail(1)](mail.md), [crontab(1)](crontab.md), [at.allow(5)](at.allow.5.md), [atd(8)](atd.md)

[Manual page](../../userland/man/pages/man1/at.1) · [All commands](README.md)
