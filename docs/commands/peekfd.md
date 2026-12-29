<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/peekfd.1. Do not edit it by hand. -->

# peekfd

Show what a running process reads and writes.

Compared with **psmisc 23.7**, the version in Debian 13, in all of its [6 test cases](../../userland/peekfd/suite).

> [!NOTE]
> **Bugs:** Other calls that move data, such as writev(2), pread(2), and sendto(2), are not shown. A traced process runs more slowly.

## Examples

Show what a process reads and writes on its standard files.

```sh
peekfd -n 1234 0 1 2
```

## Usage

```
peekfd [options] PID [FD]...
```

Attach to a running process and show the data of its read(2) and write(2) calls, on each file descriptor FD, or on every descriptor when none is given. peekfd goes on until the process ends or peekfd is interrupted, and the process then runs on by itself.

A line such as "writing fd 1:" comes before the data whenever the descriptor or the direction changes. Printable characters and newlines are shown as they are, a carriage return as a newline, a delete as a backspace, and any other byte as its value, such as \[1b]. NUL bytes are left out.

## Options

- **`-8`**, **`--eight-bit-clean`**\
  Write the bytes as they are.

- **`-n`**, **`--no-headers`**\
  Leave out the lines that name the descriptor.

- **`-c`**, **`--follow`**\
  Show the new children of the process too.

- **`-t`**, **`--tgid`**\
  Show every thread of the process, and name the thread in the headers.

- **`-d`**, **`--duplicates-removed`**\
  Leave out data equal to the data just before it. This hides a terminal's echo.

- **`-h`**, **`--help`**\
  Show a summary of the options and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Diagnostics

"Error attaching to pid N": there is no such process, it is already traced, or the caller may not trace it (ptrace(2)), or the kernel has no ptrace(2).

## Exit status

0 when the process has ended, and 1 on an error.

## Related

[strace(1)](strace.md), [lsof(8)](lsof.md), [ps(1)](ps.md), ptrace(2)

[Manual page](../../userland/man/pages/man1/peekfd.1) · [All commands](README.md)
