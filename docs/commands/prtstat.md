<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/prtstat.1. Do not edit it by hand. -->

# prtstat

Show the statistics of a process.

Compared with **psmisc 23.7**, the version in Debian 13, in all of its [2 test cases](../../userland/prtstat/suite).

## Usage

```
prtstat [-r] PID ...
```

Read each process's stat record. The summary includes process and session identifiers, scheduling policy, page faults, processor time, and memory consumption. Times are in seconds.

Use `-r` or `--raw` to see named fields in kernel units instead. Use `-V` or `--version` for the version.

## Related

[ps(1)](ps.md), proc\_pid\_stat(5)

[Manual page](../../userland/man/pages/man1/prtstat.1) · [All commands](README.md)
