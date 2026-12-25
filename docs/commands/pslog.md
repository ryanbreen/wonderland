<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pslog.1. Do not edit it by hand. -->

# pslog

List open log paths.

Compared with **psmisc 23.7**, the version in Debian 13, in all of its [1 test case](../../userland/pslog/suite).

## Usage

```
pslog PID ...
```

Inspect descriptor links under `/proc` for each process in turn. Print the process ID followed by paths ending in `.log`, each prefixed by "Log path: ". The command reads the links without opening the log files.

Use `-V` to display the version.

## Related

[ps(1)](ps.md), proc\_pid\_stat(5)

[Manual page](../../userland/man/pages/man1/pslog.1) · [All commands](README.md)
