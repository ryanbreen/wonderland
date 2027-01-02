<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/last.1. Do not edit it by hand. -->

# last

List past sessions.

Compared with **util-linux 2.38.1** in 22 and with **wtmpdb 0.73.0** in 8 of its [30 test cases](../../userland/last/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only files (`-f`) · FreeBSD: yes · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Times](#times) · [States](#states) · [Database](#database) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show the last five logins, with full dates.

```sh
last -n 5 -F
```

## Usage

```
last [OPTION]... [USER|TTY]...
```

Show the logins and the boots of this system, the newest first. When there is a database of wtmpdb(8) in `/var/log/wtmp.db`, as on Debian 13, they come from it. Without one, last reads `/var/log/wtmp` and pairs sessions with logout or system events. Match any supplied login name or terminal. In a database the name of the terminal has to be whole: tty1, and not 1.

A record of `/var/log/wtmp` that is cut off at the end of the file is passed over, and those before it are shown. The original shows none of them. When the log ends within an entry, as it can after a crash, the whole entries before it are shown.

## Options

- **`-n N`**, **`--limit N`**, **`-N`**\
  Stop after N matching rows. 0 and a number below it show all.

- **`-f FILE`**, **`--file FILE`**\
  Read this database or log. The start of the file tells which of the two it is. Repeat to read several. wtmpdb reads only the last one named.

- **`-s TIME`**, **`--since TIME`**\
  Show only the sessions that started at this time or later.

- **`-t TIME`**, **`--until TIME`**\
  Leave out what was logged after this time, as if the log ended there. A session that ended later has no end then.

- **`-p TIME`**, **`--present TIME`**\
  Show only the sessions that went on at this time.

- **`-F`**, **`--fulltimes`**\
  Show both dates with seconds and years.

- **`--time-format FORMAT`**\
  Show the times in one of these forms: notime for only the length of a session, short, which is the default, full, which is that of `-F`, and iso for ISO 8601. notime leaves out the last line too, and the last of this option and `-F` counts.

- **`-x`**, **`--system`**\
  Include shutdowns and run level changes in session history. A database has shutdowns only.

- **`-w`**, **`--fullnames`**\
  Keep long names and remote fields.

- **`-a`**, **`--hostlast`**\
  Print the remote field last.

- **`-R`**, **`--nohostname`**\
  Leave the remote field out.

- **`-i`**, **`--ip`**\
  Show the address of the remote host.

- **`-d`**, **`--dns`**\
  Show the name that `/etc/hosts` or a name server gives for the address. Without an answer, or without an address, the name in the log stays. `-i` goes before `-d`.

- **`-S`**, **`--service`**\
  Show the service that began each session, such as sshd or login. Only a database has it.

- **`-j`**, **`--json`**\
  Print the sessions of a database as JSON: a list named entries, whose members have user, tty, hostname, login, logout, and length, and the start of the database. Several databases give one list, in the order of their `-f`, and the earliest of their starts. `-n` counts in each of them, and when it leaves logins out, that database starts at the last one shown, as with wtmpdb. `-S` adds service, and `-R` leaves hostname out.

## Limits

wtmpdb takes a number for `-n` that it cannot read as no limit. last refuses it.

A session that ended before it began, after a change of the clock, has the length 00:00.

In `--json`, wtmpdb does not escape the characters that JSON reserves, pads some values with blanks, and leaves the output for an empty database open. last writes valid JSON.

Control characters in a name are shown as \* and a letter.

`-i` does not take the version of the kernel in the line of a boot for an address.

## Times

TIME is one of these. A part of a day that is left out is 0.

```
2026-12-24
2026-12-24 15:04
2026-12-24 15:04:05
2026-12-24T15:04:05
20261224150405
15:04 or 15:04:05       today
now
today, yesterday, or tomorrow, at midnight
+5min                   from now
-5days or 5days ago    before now
```

A date can have a year of two digits, and a day of the week in front that has to be the right one. A length of time has one or more numbers with a unit each: s, min, h, d, w, month, or y, or the longer names of these, ms, and us.

## States

In a database, a session or a boot without an end goes on, unless a later boot is among the rows that are shown: then it says crash. `-p` takes such a session for one that went on after the crash as well, as wtmpdb does: no record says when it ended.

In `/var/log/wtmp`, still logged in means that the process of the session is there, and on Linux that its login user is the one of the record. Without that user, which a system or a container may not keep, the session counts as gone.

still running stands for a boot or a run level that nothing in the log ended. A boot that ended without a shutdown has the time of the next shutdown in the log as its end, as with the original.

## Database

last only reads the database, and never locks it. While another program writes to it, last shows what was there before, and a write-ahead log counts up to its last complete transaction. It reads the database twice, so that a transaction that is taken back meanwhile does not show. When programs write to it without a pause for two seconds, last says so and stops. A database larger than 1 GiB is refused.

## Where it works

FreeBSD keeps its log in `/var/log/utx.log`, in a form of its own that getutxent(3) reads, and last reads that, or with `-f` an older one whose name begins with utx.log. It holds the name or the address of a host, not both, so `-i` shows 0.0.0.0 for one that it names.

## Related

[lastb(1)](lastb.md), [lastlog(8)](lastlog.md), [lslogins(1)](lslogins.md)

[Manual page](../../userland/man/pages/man1/last.1) · [All commands](README.md)
