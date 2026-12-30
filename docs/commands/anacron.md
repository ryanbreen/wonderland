<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/anacron.8. Do not edit it by hand. -->

# anacron

Run overdue periodic jobs.

Compared with **anacron 2.3**, the version in Debian 13, in all of its [5 test cases](../../userland/anacron/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
anacron [-dfnqsuT] [-t TABLE] [-S DIR] [PATTERN ...]
```

Each job line gives a period in days, a delay in minutes, a unique name, and a shell command. In place of the days, use `@daily`, `@weekly`, `@monthly`, or `@yearly`. A month is as long as the shorter of this month and the last, and a year is 365 days. A backslash at the end of a line continues it on the next one. A pattern restricts the job names.

Assignments apply to subsequent jobs. `START_HOURS_RANGE`, such as 3-22, keeps jobs from starting outside of those hours. Debian's anacron does not read it. A value that is not a range from one hour up to a later one, 24 at most, is reported, and the job runs at any hour.

A wrong line is reported and left out, and the other jobs run. A locked date file keeps concurrent invocations from running the same job. The completion date counts even if the command exits with an error.

Commands run in the root folder. Their output is mailed through `/usr/sbin/sendmail` to MAILTO, or to the caller. An empty MAILTO discards it. An address that starts with a hyphen gets no mail, because sendmail would take it for an option. Progress goes to the system log and, with `-d`, to standard error.

## Options

- **`-t TABLE`**\
  Use this schedule instead of `/etc/anacrontab`.

- **`-S DIR`**\
  Keep date files here instead of `/var/spool/anacron`.

- **`-T`**\
  Check the schedule without running jobs. The status is 1 if a line is wrong.

- **`-d`**\
  Stay attached to the terminal.

- **`-q`**\
  With `-d`, omit progress messages from standard error.

- **`-f`**\
  Ignore previous dates.

- **`-u`**\
  Record today's date without starting commands.

- **`-s`**\
  Wait for each command before starting the next.

- **`-n`**\
  Ignore delays and run serially.

## Limits

A job whose date file cannot be opened is reported, and the others still run. The reference ends there. On a full disk that has no room for the date file or the output, the job runs without them. Without a date it runs again the next time. While it waits or runs, another anacron leaves each job without a date alone. A job that writes more output than fits sees the error itself, as with the reference. Randomized delays are unavailable, as in the reference. `@daily` and `@weekly` are periods of 1 and 7 days. The reference reports them as unknown, and then runs their jobs every time. The signal SIGUSR1 ends the program like any other, and does not wait for running jobs.

[Manual page](../../userland/man/pages/man8/anacron.8) · [All commands](README.md)
