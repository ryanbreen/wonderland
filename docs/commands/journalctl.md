<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/journalctl.1. Do not edit it by hand. -->

# journalctl

Show the logs of the system in the order in which they were written.

Compared with **systemd 257.13**, the version in Debian 13, in 84 of its [85 test cases](../../userland/journalctl/suite).

**[Where it works](#where-it-works):** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **What's missing:** Unit files, `mask`, `edit`, and the files of systemd's journal. They speak for the init and the logs of Breenix, and say so on any other system. [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Times](#times) · [Order](#order) · [Levels](#levels) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

## Examples

Follow the ssh server.

```sh
journalctl -f -u sshd
```

Show what went wrong since the system started.

```sh
journalctl -b -p err
```

Show the last hour of cron without the pager.

```sh
journalctl -u cron --since '1h ago' --no-pager
```

## Usage

```
journalctl [OPTION]... [FIELD=VALUE]...
```

Breenix has no journal of systemd. Its logs are files in `/var/log`: the messages of the kernel in kernel.log, the output of each service in NAME.log, and what programs send to [syslogd(8)](syslogd.md) in the folder journal, with a number for each message, its sender, and the time since the start of the system. This command reads them as one, with the options and the formats of systemd's command. Logs of services that were rotated and packed are read in their order too.

Who may read a log is up to the mode of its file. The command says on standard error how many logs it may not read, and shows the others.

A message cannot act on the terminal. One that is not plain text appears as its size, as in \[12B blob data]. With `-a` it is written as it is, and on a terminal each control character is a backslash and three octal digits then. `-o` cat does so in any case.

## Options

### Which messages

- **`-u`**, **`--unit=NAME`**\
  Of a service: its output, what init says of it, and what its processes sent to syslogd. The kernel tells who sent a message, and init which processes are the service's, so the name in the text does not count. The option can come more than once, and NAME can be a pattern.

- **`-t`**, **`--identifier=NAME`**, **`-T`**, **`--exclude-identifier=NAME`**\
  With this name before the text, or without it. Whoever sends a message chooses that name.

- **`-k`**, **`--dmesg`**\
  Of the kernel, since the system started.

- **`-b`**, **`--boot[=WHICH]`**\
  Since the system started. `-1` is the start before, 1 the first one that the logs know, and an ID is one of `--list-boots`. all takes the option back.

- **`-S`**, **`--since=TIME`**, **`-U`**, **`--until=TIME`**\
  Not older, and older than a time.

- **`-p`**, **`--priority=LEVEL`**\
  Of this level and the more urgent ones, or a range as in warning..err. The levels are emerg, alert, crit, err, warning, notice, info, and debug, or 0 to 7.

- **`--facility=NAME,...`**\
  Of these facilities. help lists them.

- **`-g`**, **`--grep=PATTERN`**, **`--case-sensitive[=BOOL]`**\
  Whose text matches a pattern of Perl. A pattern without capitals matches both cases.

- **`-n`**, **`--lines[=N]`**\
  The last N messages, 10 without a number, the first ones with +N, or all.

- **`FIELD=VALUE`**\
  With this value in a field, as `-o` json shows them. `_PID`, `_UID`, and `_SYSTEMD_UNIT` are of the sender as the kernel knows it, and `SYSLOG_IDENTIFIER` and `SYSLOG_PID` are what the message says. Two values for one field mean either, two fields mean both, and + between them means or.

### How to show them

- **`-o`**, **`--output=FORMAT`**\
  short, short-full, short-iso, short-iso-precise, short-precise, short-unix, short-monotonic, which has the seconds since the start of the system, with-unit, cat, which is the text alone, verbose, json, json-pretty, json-sse, or json-seq.

- **`--output-fields=NAME,...`**\
  Only these fields in verbose and the forms of json.

- **`-r`**, **`--reverse`**\
  The newest first.

- **`-f`**, **`--follow`**, **`--no-tail`**\
  Show the last 10 messages, or all, and then wait for more. The other options hold for those too. When a log is rotated, the command reads the old file to its end before it goes on with the new one, so it leaves none out.

- **`-e`**, **`--pager-end`**\
  Begin at the end in the pager, with the last 1000 messages.

- **`-a`**, **`--all`**\
  Show texts in full that are long, or not plain.

- **`-l`**, **`--full`**, **`--no-full`**\
  Do not cut lines, or cut them at the width of the terminal.

- **`--utc`**\
  Times in UTC.

- **`--no-hostname`**\
  Leave the name of the host out.

- **`-q`**, **`--quiet`**\
  Do not speak of logs that you may not read, and leave out the lines that are not messages.

- **`--no-pager`**\
  Do not use a pager. `SYSTEMD_PAGER` or PAGER names one, and it is less otherwise.

### Instead of messages

- **`--list-boots`**\
  The starts of the system that the logs know, with the times of the first and the last message.

- **`--disk-usage`**\
  The size of the logs.

- **`-N`**, **`--fields`**, **`-F`**, **`--field=NAME`**\
  The names of all fields, or the values of one.

### Which logs

- **`-D`**, **`--directory=DIR`**\
  The logs in this folder.

- **`--root=DIR`**\
  The logs of the system below DIR.

- **`--system`**\
  The logs of the system, the only ones here.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version.

## Times

A time is a date and a time as in 2026-12-30 18:17:16, one of them alone, now, today, yesterday, tomorrow, @ and the seconds since 1970, or a distance as in `-1h30min` and '2 days ago'. A weekday may stand in front, and UTC, an offset, or the name of a time zone at the end.

## Order

Messages come in the order of their numbers, and other lines by the time since the start of the system. Nobody can set that time, so the order holds when the clock is set back, and `-n` shows what was written last. `--since` and `--until` go by the clock. A message says how many before it were lost when the disk was full.

## Levels

A line that a service prints has no level, and counts as info. A line of the kernel without a level counts as a warning, as in [dmesg(1)](dmesg.md). Lines in the older form of syslog carry no level, so `-p` leaves them out.

## Exit status

0, or 1 for an error, and with `-g` if nothing matches.

## Limits

`-x` is refused, because Breenix has no catalog of explanations. So are cursors, namespaces, `--vacuum-size` and its like, because [syslogd(8)](syslogd.md) keeps the journal at no more than 64 MiB by itself, and the formats export and short-delta.

A line that a service prints has the time of the first one in the same second. A log that a Breenix older than this command wrote has times only where the system started; its lines have the time of the one before.

The messages in the journal have numbers. Where some of them are missing, or a line is damaged, the command says on standard error how many in which file, and shows the rest. The same goes for a file that cannot be read.

The journal begins when syslogd first keeps one. The messages from before that are in `/var/log/syslog` and `/var/log/auth.log`. Sshd, sudo, and login also write to auth.log by themselves, and such a line appears with those of the kernel.

## Where it works

The command reads the logs of Breenix. On a system without its init, it says so and ends with status 1, except with `-D` and `--root`. It never reads a journal of systemd.

## Files

`/var/log/journal`, the messages of programs\
`/var/log`, the other logs\
`/run/breenix/services`, which processes belong to a service

## Related

[systemctl(1)](systemctl.md), [dmesg(1)](dmesg.md), [syslogd(8)](syslogd.md), [logrotate(8)](logrotate.md), [logger(1)](logger.md)

[Manual page](../../userland/man/pages/man1/journalctl.1) · [All commands](README.md)
