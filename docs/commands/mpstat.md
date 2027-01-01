<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mpstat.1. Do not edit it by hand. -->

# mpstat

Report what each processor did.

Compared with **sysstat 12.7.5**, the version in Debian 13, in 4 of its [5 test cases](../../userland/mpstat/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
mpstat [OPTION ...] [INTERVAL [COUNT]]
```

Without an INTERVAL, or with 0, report the time since boot. Otherwise report each interval of so many seconds, COUNT times or until an interrupt, and then the averages.

With `-P`, `-N`, or more than one report the heading comes with every interval. Without them it comes once, or once for each screen on a terminal.

## Options

- **`-A`**\
  Every report for all processors and nodes: the same as `-n` `-u` `-I` ALL `-N` ALL `-P` ALL. It leaves out what the system does not count.

- **`-u`**\
  The share of time that processors spent in each kind of work. This is the report without an option. Guest time is not part of user and nice time here.

- **`-n`**\
  The same for each NUMA node. Where the system has no nodes, this and `-N` are ignored, as in the original, and without another choice the report is the one of `-u`.

- **`-I SUM | CPU | SCPU | ALL`**\
  Interrupts each second: SUM is the total of a processor, CPU is each interrupt, and SCPU is each software interrupt. Names can be joined with commas.

- **`-P LIST | ALL`**\
  Report these processors: numbers and ranges such as 0,2-4, or the word all for the line that has them together. ALL also has that line.

- **`-N LIST | ALL`**\
  Report these NUMA nodes, in the same way.

- **`-T`**\
  Add the core, the socket, and the node of each processor.

- **`-H`**\
  Also list processors that are off line, and find those that come on line later.

- **`-o JSON`**\
  Write a JSON document.

- **`--dec=0`**, **`--dec=1`**, **`--dec=2`**\
  The number of decimals.

- **`-V`**, **`--help`**\
  Print the version, or a summary of the options.

## Limits

A processor whose guest time grew by more than its user time shows 0 for user time.

The idle time and the time that a processor waited for a disk can go back a little, which shows 0. A processor that went and came back counts from zero.

Some containers have files of interrupts with nothing in them. Those reports then have rows without counts, and those of `-I` SUM for single processors show 0.

With `-H` and `-I` CPU, a processor that was added after the start has a line from the next interval on.

## Environment

- **`S_COLORS`**\
  never or always. Without it only a terminal gets colors.

- **`S_COLORS_SGR`**\
  Codes for the colors, such as `N=34;1:Z=34;22`, with the letters that [sar(1)](sar.md) explains.

- **`S_TIME_FORMAT`**\
  ISO makes the date YYYY-MM-DD.

## Where it works

A report of interrupts that the system does not count is an error, and `-A` leaves it out. macOS counts neither interrupts nor nodes, so there only `-u` works. FreeBSD has `-I` SUM too. Breenix has all of them, and one node with every processor. An older Breenix has no nodes, and one before that no software interrupts. Linux has nodes only where the kernel was built for them, with `/sys/devices/system/node`.

## Related

[iostat(1)](iostat.md), [pidstat(1)](pidstat.md), [sar(1)](sar.md), [vmstat(8)](vmstat.md), proc\_stat(5)

[Manual page](../../userland/man/pages/man1/mpstat.1) · [All commands](README.md)
