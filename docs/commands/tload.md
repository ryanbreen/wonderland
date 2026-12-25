<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tload.1. Do not edit it by hand. -->

# tload

Plot load averages.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [3 test cases](../../userland/tload/suite).

## Usage

```
tload [-s SCALE] [-d SECONDS] [TTY]
```

Write a scrolling history of the one-minute load to the selected terminal or standard output. The first line gives the one-, five-, and fifteen-minute averages. Interrupt the command to stop it.

Use `-s` for a fixed number of rows per load unit. Otherwise the graph adapts to the visible samples. Use `-d` to change the five-second interval.

## Related

[uptime(1)](uptime.md), proc\_loadavg(5)

[Manual page](../../userland/man/pages/man1/tload.1) · [All commands](README.md)
