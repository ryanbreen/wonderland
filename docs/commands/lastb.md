<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lastb.1. Do not edit it by hand. -->

# lastb

List failed logins.

Compared with **util-linux 2.38.1** in all of its [9 test cases](../../userland/lastb/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only files (`-f`) · FreeBSD: only files (`-f`) · Breenix: yes

## Examples

Show the last five logins that failed, with full dates.

```sh
lastb -n 5 -F
```

## Usage

```
lastb [OPTION]... [USER|TTY]...
```

Read `/var/log/btmp` and show each attempt separately. Show newest records first. Match any supplied login name or terminal. A record that is cut off at the end of the file is passed over, and those before it are shown. The original shows none of them. When the log ends within an entry, as it can after a crash, the whole entries before it are shown.

## Options

- **`-n N`**, **`--limit N`**, **`-N`**\
  Stop after N matching rows. 0 and a number below it show all.

- **`-f FILE`**, **`--file FILE`**\
  Read the specified log. Repeat to read several logs.

- **`-s TIME`**, **`--since TIME`**\
  Show only the attempts at this time or later.

- **`-t TIME`**, **`--until TIME`**\
  Show only the attempts up to this time.

- **`-p TIME`**, **`--present TIME`**\
  Show only the attempts at this second.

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

## Where it works

FreeBSD keeps no log of failed logins, so without `-f` lastb says so and exits with status 1.

## Related

[last(1)](last.md), [utmpdump(1)](utmpdump.md)

[Manual page](../../userland/man/pages/man1/lastb.1) · [All commands](README.md)
