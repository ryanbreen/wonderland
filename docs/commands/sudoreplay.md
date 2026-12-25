<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sudoreplay.8. Do not edit it by hand. -->

# sudoreplay

Play or list the sessions that sudo logged.

Compared with **sudo 1.9.16p2**, the version in Debian 13, in all of its [39 test cases](../../userland/sudoreplay/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys](#keys) · [The list](#the-list) · [Expressions](#expressions) · [Files](#files) · [Exit status](#exit-status) · [Related](#related)

## Examples

```
# What al ran as root since yesterday, and one of these sessions:
sudoreplay -l user al runas root fromdate yesterday
sudoreplay 00000A
# All of a session's output at once:
sudoreplay -n -m 0 00000A
# Sessions of al or bo on the console:
sudoreplay -l '(' user al or user bo ')' tty console
```

## Usage

```
sudoreplay [-FhnRS] [-d DIR] [-f LIST] [-m SECONDS] [-s FACTOR] ID[@OFFSET]
sudoreplay [-d DIR] -l [EXPRESSION]
```

sudo logs what a command reads and writes if the policy has `log_input`, `log_output`, or one of the other settings that [sudoers(5)](sudoers.5.md) describes under SESSION LOGS. sudoreplay writes the output of such a session to standard output, with the pauses that it had, or lists the sessions. It reads the logs of the original sudo too.

ID is what the record of a command has as TSID: six digits and upper case letters, or a path below the directory of the logs. An absolute path is possible too. OFFSET is a number of seconds, such as 90 or 2.5. What came before it is shown without a pause.

A line with the command comes first. If the terminal has fewer lines or columns than that of the session had, a warning says so, because the output may look wrong then. In a pipe or a file, the line break after the first line comes behind the output of the command, as in the original.

The output of a session goes to the terminal as it is, control sequences included. So play only the logs of a sudo that you trust.

## Options

- **`-d`**, **`--directory=DIR`**\
  Read the logs in DIR. The default is `/var/log/sudo-io`.

- **`-f`**, **`--filter=LIST`**\
  Show only these streams, separated by commas: stdin, stdout, stderr, ttyin, and ttyout. The first three are those that were no terminal, and the last two are what was typed and shown there. The default is stdout,stderr,ttyout.

- **`-F`**, **`--follow`**\
  Do not stop at the end of a log that sudo still writes. sudo takes the write permission of the file timing away when the log is complete. A session that is logged with `iolog_flush` can be followed as it runs.

- **`-l`**, **`--list`**\
  List the sessions that match EXPRESSION, or all of them, in the order of their names.

- **`-m`**, **`--max-wait=SECONDS`**\
  Do not wait longer than this between two pieces of output. SECONDS can have a fraction, and 0 or less takes the pauses away.

- **`-n`**, **`--non-interactive`**\
  Read no keys, and leave the size of the terminal as it is.

- **`-R`**, **`--no-resize`**\
  Leave the size of the terminal as it is.

- **`-s`**, **`--speed=FACTOR`**\
  Play so many times as fast. With 0.5 it takes twice as long. A negative number takes the pauses away. 0 is an error, where the original waits without end.

- **`-S`**, **`--suspend-wait`**\
  Wait also for as long as the command was suspended.

- **`-h`**, **`--help`**\
  Show help.

- **`-V`**, **`--version`**\
  Show the version.

## Keys

If standard input and output are a terminal, and without `-n`, these keys work:

- **`Space`**\
  Stop the output. Any key lets it go on.

- **`Enter`**\
  Go on with the next piece of output at once.

- **`<`**\
  Play half as fast.

- **`>`**\
  Play twice as fast.

On a terminal whose name in TERM starts with xterm, sudoreplay also asks for the size that the session had, and for the old size at the end. Many terminals do not follow that, or only if their settings allow it. sudoreplay waits a second for it.

## The list

Each session has one line, with fields as in the log file of sudo: the time, the caller, and then the host, the terminal, the directory, the target user, the group if `-g` named one, the ID, and the command. A field whose value is not known is left out. A control character is shown as # and three octal digits, and a value with a space gets quotes. A log without the file log.json does not say where the words of a command end, so its command is shown without quotes.

A log that cannot be read is named on standard error, and the list goes on. Symbolic links are not followed.

## Expressions

- **`command PATTERN`**\
  The command with its arguments matches PATTERN, an extended regular expression.

- **`cwd DIR`**\
  The command ran in this directory.

- **`fromdate DATE`**\
  The command ran at this time or later.

- **`group GROUP`**\
  `-g` named this group.

- **`host HOST`**\
  The command ran on this host.

- **`runas USER`**\
  The command ran as this user.

- **`todate DATE`**\
  The command ran at this time or earlier.

- **`tty TERMINAL`**\
  The caller had this terminal. It can have `/dev/` in front, and need not.

- **`user USER`**\
  This user called sudo.

A name can be shortened as long as only one fits. An exclamation mark in front of a term turns it around. Terms next to each other, or with and between them, must both match, and with or between them one is enough. They are read from the left to the right, and neither goes first, so use parentheses, as words of their own, where both occur.

DATE is as for [date(1)](date.md), such as "10:01 am 9/17/2009", "17 Sep 2009", "2009-09-17 10:01:00", yesterday, "2 hours ago", or "a week ago". A date without a time is its first second. "this Friday" is the next one, or today, and "next Friday" the one a week after that. "next week" is in one week, where the original goes two weeks ahead, as its manual warns.

## Files

- **`/var/log/sudo-io/00/00/01`**\
  The log of the session 000001. It has the files log and log.json, about the command, timing, with each event, and stdin, stdout, stderr, ttyin, and ttyout.

All files of a log but log and log.json are compressed, or none is, and timing tells which. The original looks at each file, so it shows a compressed file that the command wrote into an uncompressed log as the text in it, and sudoreplay shows the bytes that were written.

## Exit status

0 for success, and 1 for an error or a session in which nothing was logged. In a list, a log that cannot be read does not count as an error.

## Related

[script(1)](script.md), [scriptreplay(1)](scriptreplay.md), [sudoers(5)](sudoers.5.md), [sudo(8)](sudo.md)

[Manual page](../../userland/man/pages/man8/sudoreplay.8) · [All commands](README.md)
