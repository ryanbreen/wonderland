<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/last.1. Do not edit it by hand. -->

# last

List past sessions.

Compared with **util-linux 2.38.1** in all of its [23 test cases](../../userland/last/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** The newer login databases of Debian 13, `wtmpdb` and `lastlog2`.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Times](#times) · [States](#states) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show the last five logins, with full dates.

```sh
last -n 5 -F
```

## Usage

```
last [OPTION]... [USER|TTY]...
```

Read `/var/log/wtmp` and pair sessions with logout or system events. Show newest records first. Match any supplied login name or terminal. A record that is cut off at the end of the file is passed over, and those before it are shown. The original shows none of them. When the log ends within an entry, as it can after a crash, the whole entries before it are shown.

## Options

- **`-n N`**, **`--limit N`**, **`-N`**\
  Stop after N matching rows. 0 and a number below it show all.

- **`-f FILE`**, **`--file FILE`**\
  Read the specified log. Repeat to read several logs.

- **`-s TIME`**, **`--since TIME`**\
  Show only the sessions that started at this time or later.

- **`-t TIME`**, **`--until TIME`**\
  Leave out what was logged after this time, as if the log ended there. A session that ended later has no end then.

- **`-p TIME`**, **`--present TIME`**\
  Show only the sessions that went on at this time.

- **`-F`**, **`--fulltimes`**\
  Show both dates with seconds and years.

- **`--time-format FORMAT`**\
  Show the times in one of these forms: notime for only the length of a session, short, which is the default, full, which is that of `-F`, and iso for ISO 8601. notime leaves out the last line too, and `-F` cannot come with this option.

- **`-x`**, **`--system`**\
  Include shutdowns and run level changes in session history.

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

still logged in means that the process of the session is there, and on Linux that its login user is the one of the record. Without that user, which a system or a container may not keep, the session counts as gone.

still running stands for a boot or a run level that nothing in the log ended. A boot that ended without a shutdown has the time of the next shutdown in the log as its end, as with the original.

## Where it works

FreeBSD keeps its log in `/var/log/utx.log`, in a form of its own that getutxent(3) reads, and last reads that, or with `-f` an older one whose name begins with utx.log. It holds the name or the address of a host, not both, so `-i` shows 0.0.0.0 for one that it names.

## Related

[lastb(1)](lastb.md), [lastlog(8)](lastlog.md)

[Manual page](../../userland/man/pages/man1/last.1) · [All commands](README.md)
