<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/vmstat.1. Do not edit it by hand. -->

# vmstat

Sample memory, process, disk, and CPU activity.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [6 test cases](../../userland/vmstat/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: yes · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Show what the system does, once a second, five times.

```sh
vmstat -w 1 5
```

Show the traffic of one partition, every five seconds.

```sh
vmstat -p sda1 5
```

## Usage

```
vmstat [OPTION]... [SECONDS [COUNT]]
```

Give an interval for repeated reports and optionally a count. The initial report includes averages since boot. Later rows cover individual intervals.

## Options

- **`-a`**, **`-s`**, **`-f`**, **`-m`**\
  Show active memory, detailed totals, forks, or slab data. The slab caches are in the order of their names, and Pages counts the objects in each slab.

- **`-d`**, **`--disk`**\
  Show what each disk has done since boot: requests, requests merged with a neighbor, sectors, and milliseconds, for reads and for writes. Under `cur` are the requests in flight, in thousands, and under `sec` the seconds that the disk was busy. Partitions are left out.

- **`-D`**, **`--disk-sum`**\
  Count the disks and the partitions, and add up what `-d` shows. The last three lines are in thousands of requests and in seconds.

- **`-p DEVICE`**, **`--partition DEVICE`**\
  Show the reads and writes of one partition or disk, and the sectors of each. DEVICE can start with `/dev/`.

- **`-S UNIT`**, **`-w`**, **`-t`**, **`-n`**, **`-y`**\
  Select k, K, m, or M units, widen columns, add timestamps, print one heading, or omit the boot average.

Headings are repeated when a terminal's rows are full, or each 21 rows where the output is not a terminal. With SECONDS, `-d`, `-m`, and `-p` repeat their report too, and `-s` and `-D` do not. Only one of `-d`, `-D`, `-m`, `-p`, and `-s` can be given. `-f` prints the forks whatever else is asked.

## Limits

A device counts as a disk when it has a directory in `/sys/block`. Without that directory, a device is a partition when its name is another's with a number after it, as in sda1 and nvme0n1p1. The original finds no disk there.

The first row's cs is context switches a second. The original divides by the processor's ticks since boot in that row, and shows a much smaller number.

## Where it works

On FreeBSD the memory columns are those of [free(1)](free.md), blocks in and out are what the disks read and wrote, and time waiting for a disk is not counted. FreeBSD has no slabinfo(5), so `-m` fails. macOS lacks the counters, so vmstat is not supported there: it says so and exits with status 1.

## Related

[free(1)](free.md), [iostat(1)](iostat.md), [top(1)](top.md)

[Manual page](../../userland/man/pages/man1/vmstat.1) · [All commands](README.md)
