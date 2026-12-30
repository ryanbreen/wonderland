<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sa.8. Do not edit it by hand. -->

# sa

Summarize process accounting by command or user.

Compared with **GNU Accounting Utilities 6.6.4**, the version in Debian 13, in all of its [50 test cases](../../userland/sa/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

List all commands that ran, with their share of the time.

```sh
sa -a -c
```

## Usage

```
sa [OPTION]... [FILE]
```

Read the accounting records in FILE (by default `/var/log/account/pacct`), add the totals kept in `/var/log/account/savacct` and `/var/log/account/usracct`, and print one row per command, total first. Times print in minutes (re real, cp cpu), I/O as operations per call (avio), and memory as kilobytes per call (k). A command run once, or with an unprintable name, is grouped as \*\*\*other. A row for processes that forked without exec ends in \*.

## Options

- **`-m`**, **`--user-summary`**; **`--group-summary`**\
  One row per user or per group.

- **`-u`**, **`--print-users`**\
  One line per record: user, cpu seconds, memory, I/O, and command.

- **`-s`**, **`--merge`**\
  Add the records to the summary files and print nothing. A missing summary file starts empty; one that cannot be read stops sa with status 1 before anything is written. The new files are written beside the old ones and then renamed over them, the old ones kept until both renames succeed, so a failed write or rename leaves both files with their old totals.

- **`-a`**, **`--list-all-names`**\
  List rare and unprintable commands instead of grouping them.

- **`-v`**, **`--threshold N`**; **`-f`**, **`--not-interactive`**\
  Ask whether to group each command used N times or fewer as \*\*junk\*\*, reading y or n from standard input; with `-f`, group them all.

- **`-c`**, **`-j`**, **`-l`**, **`-t`**, **`-p`**, **`-P`**\
  Add percentages, print seconds per call, split user and system time, add real over cpu time, show faults and swaps, or show them per call.

- **`-D`**, **`-K`**\
  Show total I/O, or the cpu-storage integral, and sort by it.

- **`-n`**, **`-b`**, **`-d`**, **`-k`**, **`--sort-real-time`**, **`-r`**\
  Sort by calls, cpu per call, average I/O, average memory, or real time; `-r` reverses the order.

- **`-i`**, **`--dont-read-summary-files`**\
  Leave the summary files out.

- **`--other-acct-file`**, **`--other-savacct-file`**, **`--other-usracct-file FILE`**\
  Read other files.

## Diagnostics

Extra operands, a bad `--ahz` or `-v` value, and conflicting reports are reported on standard output, as GNU sa reports them, and sa exits with status 1.

## Where it works

On macOS a file that Apple's accton(8) made is read too. Such a record has no count of page faults, and its times are in units of 1/64 second.

On FreeBSD the kernel writes to `/var/account/acct`, and a file that it wrote is read. Its records have times to the microsecond and no process ID, exit status, or count of page faults. The summaries are `/var/account/savacct.wonderland` and `/var/account/usracct.wonderland`, because the system's own savacct and usracct are of another form. sa does not touch those. Its records count I/O in operations and memory in kilobytes, and those are the numbers here.

## Related

[accton(8)](accton.md), [lastcomm(1)](lastcomm.md), [dump-acct(8)](dump-acct.md), acct(5)

[Manual page](../../userland/man/pages/man8/sa.8) · [All commands](README.md)
