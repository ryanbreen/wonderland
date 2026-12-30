<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/journalctl.1. Do not edit it by hand. -->

# journalctl

Show the logs of the system in the order of their times.

Compared with **systemd 257.13**, the version in Debian 13, in all of its [72 test cases](../../userland/journalctl/suite).

**[Where it works](#where-it-works):** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **What's missing:** Unit files, `mask`, `edit`, and the files of systemd's journal. They speak for the init and the logs of Breenix, and say so on any other system. [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Times](#times) · [Levels](#levels) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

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

Breenix has no journal of systemd. Its logs are files in `/var/log`: the messages of the kernel in kernel.log, the output of each service in NAME.log, and what programs send to [syslogd(8)](syslogd.md) in messages, syslog, and auth.log. This command reads them as one, in the order of their times, with the options and the formats of systemd's command. Logs that [logrotate(8)](logrotate.md) rotated and packed are read in their order too.

Who may read a log is up to the mode of its file. The command says on standard error how many logs it may not read, and shows the others.

A message cannot act on the terminal. One that is not plain text appears as its size, as in \[12B blob data]. With `-a` it is written as it is, and on a terminal each control character is a backslash and three octal digits then. `-o` cat does so in any case.

## Options

### Which messages

- **`-u`**, **`--unit=NAME`**\
  Of a service: its output, what init says of it, and what its program sent to syslogd. The option can come more than once, and NAME can be a pattern.

- **`-t`**, **`--identifier=NAME`**, **`-T`**, **`--exclude-identifier=NAME`**\
  With this name before the text, or without it.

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
  With this value in a field, as `-o` json shows them. Two values for one field mean either, two fields mean both, and + between them means or.

### How to show them

- **`-o`**, **`--output=FORMAT`**\
  short, short-full, short-iso, short-iso-precise, short-precise, short-unix, with-unit, cat, which is the text alone, verbose, json, json-pretty, json-sse, or json-seq.

- **`--output-fields=NAME,...`**\
  Only these fields in verbose and the forms of json.

- **`-r`**, **`--reverse`**\
  The newest first.

- **`-f`**, **`--follow`**, **`--no-tail`**\
  Show the last 10 messages, or all, and then wait for more. When a log is rotated, the command goes on in the new one.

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

## Limits

`-x` is refused, because Breenix has no catalog of explanations. So are cursors, namespaces, `--vacuum-size` and its like, for which [logrotate(8)](logrotate.md) is there, and the formats export, short-monotonic, and short-delta.

A log of a service has the time at which the line was read, in whole seconds. A log that a Breenix older than this command wrote has times only where the system started; its lines have the time of the one before.

The order is that of the times. When the clock is set back, what is written after that comes before older lines with a later time, and `-n` can leave it out. `-f` shows every line as it comes.

## Times

A time is a date and a time as in 2026-12-30 18:17:16, one of them alone, now, today, yesterday, tomorrow, @ and the seconds since 1970, or a distance as in `-1h30min` and '2 days ago'. A weekday may stand in front, and UTC, an offset, or the name of a time zone at the end.

## Levels

A line that a service prints has no level, and counts as info. A line of the kernel without a level counts as a warning, as in [dmesg(1)](dmesg.md). Lines in the older form of syslog carry no level, so `-p` leaves them out.

## Exit status

0, or 1 for an error, and with `-g` if nothing matches.

## Where it works

The command reads the logs of Breenix. On a system without its init, it says so and ends with status 1, except with `-D` and `--root`. It never reads a journal of systemd.

## Files

`/var/log`, `/etc/syslog.conf`, `/etc/logrotate.conf`

## Related

[systemctl(1)](systemctl.md), [dmesg(1)](dmesg.md), [syslogd(8)](syslogd.md), [logrotate(8)](logrotate.md), [logger(1)](logger.md)

[Manual page](../../userland/man/pages/man1/journalctl.1) · [All commands](README.md)
