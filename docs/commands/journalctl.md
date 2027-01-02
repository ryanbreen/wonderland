<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/journalctl.1. Do not edit it by hand. -->

# journalctl

Show the logs of the system in the order in which they were written.

Compared with **systemd 257.13**, the version in Debian 13, in 164 of its [165 test cases](../../userland/journalctl/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only files (`--file` and `-D`) · FreeBSD: only files (`--file` and `-D`) · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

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
journalctl [OPTION]... [FIELD=VALUE|PATH]...
```

On Linux, show the messages in the files of systemd's journal: those of the kernel, the output of the services, and what programs sent to syslog and to the journal. The files are read directly, whether their long texts are packed with zstd, lz4, or xz, or not at all, and in the compact form too.

`On Breenix,` the logs are files in `/var/log`: the messages of the kernel in kernel.log, the output of each service in NAME.log, and what programs send to [syslogd(8)](syslogd.md) in the folder journal, with a number for each message, its sender, and the time since the start of the system. This command reads them as one, with the same options and formats. Logs of services that were rotated and packed are read in their order too. What only the journal of systemd has is marked with "systemd" below.

Who may read a log is up to the mode of its file. The command shows what you may read, and says on standard error that there is more.

A message cannot act on the terminal. One that is not plain text appears as its size, as in \[12B blob data]. With `-a` it is written as it is, and on a terminal each control character is a backslash and three octal digits then. `-o` cat does so in any case.

## Options

### Which messages

- **`-u`**, **`--unit=NAME`**\
  Of a service, or with systemd of any unit: its output, what the service manager says of it, and what its processes sent to the log. The kernel tells who sent a message, so the name in the text does not count. The option can come more than once, and NAME can be a pattern.

- **`--user-unit=NAME`**\
  systemd: of a unit of your own manager.

- **`-I`**, **`--invocation=RUN`**\
  systemd: of one run of the unit of `-u`: 0 is the last one, as `-I` is, `-1` the one before, 1 the first, or an ID.

- **`-t`**, **`--identifier=NAME`**, **`-T`**, **`--exclude-identifier=NAME`**\
  With this name before the text, or without it. Whoever sends a message chooses that name.

- **`-k`**, **`--dmesg`**\
  Of the kernel, since the system started.

- **`-b`**, **`--boot[=WHICH]`**\
  Since the system started. `-1` is the start before, 1 the first one that the logs know, and an ID is one of `--list-boots`, with its hyphens or without them, as [hostnamectl(1)](hostnamectl.md) shows it. all takes the option back.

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

- **`-c`**, **`--cursor=CURSOR`**, **`--after-cursor=CURSOR`**\
  From this message on, or from the one behind it. `--show-cursor` prints the cursor of the last message.

- **`--cursor-file=FILE`**\
  What came since the cursor in FILE, which then gets the last one. So each run of a script shows what is new. With `-f` FILE gets it after each batch of messages.

- **`FIELD=VALUE`**\
  With this value in a field, as `-o` json shows them. `_PID`, `_UID`, and `_SYSTEMD_UNIT` are of the sender as the kernel knows it, and `SYSLOG_IDENTIFIER` and `SYSLOG_PID` are what the message says. Two values for one field mean either, two fields mean both, and + between them means or.

- **`PATH`**\
  systemd: of this program, or of the kernel about this device.

### How to show them

- **`-o`**, **`--output=FORMAT`**\
  short, short-full, short-iso, short-iso-precise, short-precise, short-unix, short-monotonic, which has the seconds since the start of the system, with-unit, cat, which is the text alone, verbose, json, json-pretty, json-sse, json-seq, or export, which systemd-journal-remote reads. With systemd also short-delta, which has the time since the message before.

- **`--output-fields=NAME,...`**\
  Only these fields in verbose, export, cat, and the forms of json.

- **`-x`**, **`--catalog`**\
  systemd: with an explanation, for the messages that have one.

- **`-r`**, **`--reverse`**\
  The newest first.

- **`-f`**, **`--follow`**, **`--no-tail`**\
  Show the last 10 messages, or all, or with a cursor every message since that one, and then wait for more. The other options hold for those too. When a log is rotated, the command reads the old file to its end before it goes on with the new one, so it leaves none out.

- **`-e`**, **`--pager-end`**\
  Begin at the end in the pager, with the last 1000 messages.

- **`-a`**, **`--all`**\
  Show texts in full that are long, or not plain.

- **`-l`**, **`--full`**, **`--no-full`**\
  Do not cut lines, or cut them at the width of the terminal.

- **`--truncate-newline`**\
  systemd: only the first line of each message.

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

- **`--list-invocations`**\
  systemd: the runs of the unit of `-u`.

- **`--list-namespaces`**\
  systemd: the namespaces that have a journal.

- **`--header`**, **`--verify`**\
  systemd: what the files say of themselves, or a check that they are whole. A sealed file fails the check for want of its key.

- **`--list-catalog`**, **`--dump-catalog [ID]...`**\
  systemd: the explanations that `-x` shows. `--update-catalog` has nothing to do, because their files are read themselves.

### What to do with the journal

All of these are for root.

- **`--rotate`**\
  Begin new files. On Breenix each log in `/var/log` that is not empty gets one, and the last four old files of each stay. When one of their names belongs to a file that is no log, or a log cannot be moved, the command says so, leaves that log as it is, does the others, and ends with status 1.

- **`--sync`**\
  systemd: have journald write all messages to the disk.

- **`--flush`**, **`--relinquish-var`**, **`--smart-relinquish-var`**\
  systemd: move the journal from `/run` to `/var`, or write to `/run` again. The last does so only if `/var` is on another disk than /.

- **`--vacuum-size=SIZE`**, **`--vacuum-files=N`**, **`--vacuum-time=TIME`**\
  Remove the oldest files until the others take no more than SIZE, are no more than N, or began after TIME. Files that are still written to stay, so `--rotate` goes well with these. A file with such a name that is no file of the journal stays too.

### Which logs

- **`-D`**, **`--directory=DIR`**\
  The logs in this folder. Links in it lead where they do for every other command.

- **`-i`**, **`--file=PATTERN`**\
  systemd: these files of the journal.

- **`--root=DIR`**\
  The logs of the system below DIR. Links there lead to places below DIR.

- **`--image=FILE`**\
  The logs of a system in a disk image, or on a disk, for root: in the partition whose type says that it is the root for this kind of machine, by the Discoverable Partitions Specification, or else in the only one of the type for Linux in general, or in a file system without partitions. The image is mounted where this command alone sees it, and is let go when the command ends, however that comes. A command that only reads changes nothing in it, and does not replay a journal. One that changes something has the image for itself.

- **`-M`**, **`--machine=NAME`**\
  systemd: the journal of a container that systemd-machined(8) lists, for root. `.host` is this system.

- **`--system`**, **`--user`**\
  The logs of the system, the only ones on Breenix, or with systemd your own.

- **`-m`**, **`--merge`**\
  systemd: also what came from other systems. Without it, only the journal of the machine in `/etc/machine-id` is read and counted, with all that is below `/run`. `--vacuum-size` and its like then remove files of this machine alone, and with `-m` those of the others too. A system without that ID has no files of its own to remove. `-D` takes all that is in its folder.

- **`--namespace=NAME`**\
  systemd: the journal of a namespace, that and the usual one with +NAME, or all of them with '\*'.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version.

## Times

A time is a date and a time as in 2026-12-30 18:17:16, one of them alone, now, today, yesterday, tomorrow, @ and the seconds since 1970, or a distance as in `-1h30min` and '2 days ago'. A weekday may stand in front, and UTC, an offset, or the name of a time zone at the end.

## Order

With systemd, the messages that one journald wrote come in the order of their numbers, others of one start of the system by the time since it, and the rest by the clock.

On Breenix, messages come in the order of their numbers, and other lines by the time since the start of the system. Nobody can set that time, so the order holds when the clock is set back, and `-n` shows what was written last. `--since` and `--until` go by the clock. A message says how many before it were lost when the disk was full.

## Levels

This is about Breenix. A line that a service prints has no level, and counts as info. A line of the kernel without a level counts as a warning, as in [dmesg(1)](dmesg.md). Lines in the older form of syslog carry no level, so `-p` leaves them out.

## Exit status

0, or 1 for an error, and with `-g` if nothing matches.

## Limits

With systemd, nothing here makes or checks the seals of files, so `--setup-keys` and `--verify-key` are refused, because the published format of the files leaves out how the keys are made. `--verify` checks without a key that the seals are all there and in their order.

`--image` mounts the root alone, and no other partition of the image. One that is encrypted is refused, and so is `--image-policy`, because nothing here checks how an image is protected. `--vacuum-*` are refused in a file system that the running system can only read.

`--image` refuses an image that is in use: one that another program has locked, as a virtual machine does with its disk, or that a loop device shows, and a disk that is mounted, or a partition of which is. Several commands can read one at a time, also where a loop device shows it that takes no writes. When the file system was not unmounted, and its journal is to be replayed, a command can read it, and one that would change something is refused: mount it once first, or run [fsck(8)](fsck.md) on it.

On Breenix, `-x` is refused, because there is no catalog of explanations. So are namespaces and the format short-delta. [syslogd(8)](syslogd.md) keeps the journal at no more than 64 MiB by itself.

A cursor of Breenix names a message of the journal by its number, and a line of another log by the log, its time, and its place below the last mark of the time in the file. Each file begins with such a mark, so that no two messages have the same cursor. When that message is gone, the time counts.

A line that a service prints has the time of the first one in the same second. A log that a Breenix older than this command wrote has times only where the system started; its lines have the time of the one before.

The messages in the journal have numbers. Where some of them are missing, or a line is damaged, the command says on standard error how many in which file, and shows the rest. The same goes for a file that cannot be read.

The journal begins when syslogd first keeps one. The messages from before that are in `/var/log/syslog` and `/var/log/auth.log`. Sshd, sudo, and login also write to auth.log by themselves, and such a line appears with those of the kernel.

## Where it works

On Linux the command reads the journal of systemd, and on Breenix the logs of its init. `--file`, and `-D` with a folder of such files, read them on every system. On one with neither, it says so and ends with status 1.

## Files

`/var/log/journal`, `/run/log/journal`, the journal, or on Breenix the messages of programs\
`/var/log`, the other logs of Breenix\
`/run/breenix/services`, which processes belong to a service

## Related

[systemctl(1)](systemctl.md), [dmesg(1)](dmesg.md), [syslogd(8)](syslogd.md), [logrotate(8)](logrotate.md), [logger(1)](logger.md)

[Manual page](../../userland/man/pages/man1/journalctl.1) · [All commands](README.md)
