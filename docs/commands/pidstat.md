<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pidstat.1. Do not edit it by hand. -->

# pidstat

Report what each process or thread did.

Compared with **sysstat 12.7.5**, the version in Debian 13, in 5 of its [6 test cases](../../userland/pidstat/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Reports](#reports) · [Exit status](#exit-status) · [Environment](#environment) · [Where it works](#where-it-works) · [Related](#related)

## Usage

```
pidstat [OPTION ...] [INTERVAL [COUNT]] [-e PROGRAM ARGUMENT ...]
```

Without an INTERVAL, or with 0, report the time since boot. Otherwise report each interval of so many seconds, COUNT times or until an interrupt, and then the averages.

Without `-p`, only tasks that did something are in a report. For `-s`, `-v`, and `-R` those are the tasks whose values went up or down, and for `-r` those with a page fault or another size. In the averages, sizes, threads, and descriptors are the mean of the readings. A process that takes the ID of another starts from zero.

## Options

- **`-p LIST`**\
  Report these processes, whether they do something or not. LIST has numbers, SELF for pidstat itself, or ALL.

- **`-e PROGRAM ARGUMENT ...`**\
  Run the program and report it until it ends, together with the processes of `-p`. This is the last option. Without an INTERVAL there is one report, when the program has ended. It has only the processes of `-p`, because the program is no longer there.

- **`-C PATTERN`**\
  Report tasks whose name matches this regular expression.

- **`-G PATTERN`**\
  Report processes whose name matches. With `-t`, that includes all of their threads.

- **`-U [USER]`**\
  Show the names of users, and report only the tasks of USER.

- **`-t`**\
  Add the threads. The line of a process has a `-` for the thread, and each thread follows on a line of its own with `|__` before its name.

- **`-T TASK | CHILD | ALL`**\
  Report the tasks, or the time and the faults of their children that have ended, or both. CHILD has only the reports of `-u` and `-r`.

- **`-l`**\
  Show the whole command.

- **`-I`**\
  Divide the time by the number of processors, so that all of them are 100%.

- **`-h`**\
  Put every report on one line, for a script. The heading begins with #, and there are no averages.

- **`-H`**\
  Give times as seconds since 1970.

- **`--human`**\
  Give sizes a unit, and percentages a percent sign.

- **`--dec=0`**, **`--dec=1`**, **`--dec=2`**\
  The number of decimals.

- **`-V`**, **`--help`**\
  Print the version, or a summary of the options.

## Limits

`-U` with a user that does not exist, and a `-C` or `-G` that is not a regular expression, are errors. The original then reports every task, or none.

`-U` with a user leaves out the tasks whose user ID has no name. The original shows them for every user.

`-T` CHILD with only the reports that it does not have is an error that says so.

A task whose guest time grew by more than its user time shows 0 for user time.

When a signal ends the program of `-e`, the original has the status 0.

Names, arguments, and owners have a ? in place of each control character, so that a process cannot change the terminal of who looks at it. The original prints them as they are.

## Reports

- **`-u`**\
  Processor time. This is the report without an option.

- **`-r`**\
  Page faults, and the size of memory.

- **`-d`**\
  KiB read, written, and written but dropped, and the delay for input and output in clock ticks. `-1` is for what the system does not let you see.

- **`-w`**\
  Context switches that the task asked for, and those that it did not.

- **`-s`**\
  The size of the stack, and the part in use. A process whose stack the system does not let you see is left out, and is not in the other reports beside this one either.

- **`-v`**\
  The number of threads, and of open files.

- **`-R`**\
  The real-time priority, and the scheduling policy.

## Exit status

With `-e`, the status of the program, or 128 and the number of the signal that ended it. It is 4 if the program cannot start.

## Environment

- **`S_COLORS`**\
  never or always. Without it only a terminal gets colors.

- **`S_COLORS_SGR`**\
  Codes for the colors, such as `N=34;1:Z=34;22`, with the letters that [sar(1)](sar.md) explains.

- **`S_TIME_FORMAT`**\
  ISO makes the date YYYY-MM-DD.

## Where it works

A report that the system has no counters for is an error. On macOS and FreeBSD those are `-d`, `-s`, `-w`, and `-T` CHILD, and on macOS `-R` too. FreeBSD tells the policy of a process, and not that of the kernel, process 0, or of one thread, which have a `-` there. On both systems, the time that a task waited for a processor, and the processor that it ran on, are a `-` in the report of `-u`.

## Related

[iostat(1)](iostat.md), [mpstat(1)](mpstat.md), [ps(1)](ps.md), [sar(1)](sar.md), [top(1)](top.md), proc\_pid\_stat(5)

[Manual page](../../userland/man/pages/man1/pidstat.1) · [All commands](README.md)
