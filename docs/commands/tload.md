<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tload.1. Do not edit it by hand. -->

# tload

Plot load averages.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [3 test cases](../../userland/tload/suite).

> [!NOTE]
> See [Differences](#differences) for what is missing or different.

## Examples

Draw the load every 2 seconds, with 4 rows for each process that runs:

```
    tload -d 2 -s 4
```

## Usage

```
tload [-s SCALE] [-d SECONDS] [TTY]
```

Draw the load average of the last minute as a graph on TTY, or on the standard output. The top row gives the averages of the last minute, 5 minutes, and 15 minutes. Each reading adds a column on the right, and when the screen is full, the graph moves one column to the left. Interrupt tload to stop it.

A column is as high as the load. A `*` is a row of it, and at each whole unit of load there is a tick: a `=` inside the column, and a `-` above it. So a column with two `=` marks a load of 2 or more.

One unit of load has as many rows as the screen. Where the load doesn't fit, the rows of a unit are halved until it does, for that column only: the ticks of a high load stand closer than those of the columns beside it. Operands after TTY are ignored.

## Options

- **`-s`**, **`--scale SCALE`**\
  Give one unit of load SCALE rows instead, which can be a fraction. It is halved in the same way. 0 means the height of the screen.

- **`-d`**, **`--delay SECONDS`**\
  Read the load after each of this whole number of seconds instead of 5.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the release.

## Differences

The tload of procps writes over the start of an ordinary file that is given as TTY, and ours refuses anything that isn't a terminal. When the size of the terminal changes, that of procps begins a new graph, and ours draws the columns that it has again, at the scale of the new height. On a screen of one row, ours shows the averages, and that of procps stays empty.

## Related

[uptime(1)](uptime.md), [w(1)](w.md), proc\_loadavg(5)

[Manual page](../../userland/man/pages/man1/tload.1) · [All commands](README.md)
