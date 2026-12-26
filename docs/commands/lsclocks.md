<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsclocks.1. Do not edit it by hand. -->

# lsclocks

List the clocks of the system.

Compared with **util-linux 2.42.4** in all of its [11 test cases](../../userland/lsclocks/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Columns](#columns) · [Environment](#environment) · [Exit status](#exit-status) · [Related](#related)

## Examples

Show for how many seconds the machine has been on, sleep included.

```sh
lsclocks -t boottime
```

Show the clocks as durations, with the processor time of process 1.

```sh
lsclocks --no-discover-rtc -c 1 -o NAME,REL_TIME
```

## Usage

```
lsclocks [OPTION]...
```

lsclocks shows the time and the resolution of each clock: those that the kernel keeps for all programs (clock\_gettime(2)), those of devices such as network cards, and the hardware clocks that run while the machine is off.

## Options

- **`-c`**, **`--cpu-clock PID`**\
  Show also how much processor time this process has used. May be given more than once.

- **`-d`**, **`--dynamic-clock PATH`**\
  Show also the clock of this device. May be given more than once.

- **`--no-discover-dynamic`**\
  Do not show the clocks of the devices in `/dev` whose names start with ptp.

- **`--no-discover-rtc`**\
  Do not show the hardware clocks in `/dev`, whose names start with rtc. Those that you may not read are left out in any case.

- **`-x`**, **`--rtc PATH`**\
  Show also this hardware clock. May be given more than once.

- **`-J`**, **`--json`**\
  Write JSON.

- **`-n`**, **`--noheadings`**\
  Leave out the column names.

- **`-o`**, **`--output LIST`**\
  Show the columns that LIST names, with a comma between them. With a + before them, show them after the usual ones, which are ID, NAME, TYPE, TIME, RESOL, and `ISO_TIME`.

- **`--output-all`**\
  Show every column.

- **`-r`**, **`--raw`**\
  Separate the values with one space, and write a space in a value as \\x20.

- **`-t`**, **`--time CLOCK`**\
  Show only the time of one clock of the kernel. CLOCK is its ID, its NAME, or its CLOCK.

- **`-h`**, **`--help`**\
  Show a summary.

- **`-V`**, **`--version`**\
  Show the release.

## Limits

A clock that the kernel does not have is left out. macOS has realtime, monotonic, and monotonic-raw, and nothing else that lsclocks shows. Breenix has no tai and no alarm clocks, and beside its hardware clock no clocks of devices or of processes.

A hardware clock is taken to run in UTC, as Linux sets it unless it is told otherwise. The lsclocks of util-linux takes it to run in the zone of TZ, or in that of the machine.

Debian 13 has no lsclocks. This one follows util-linux 2.42.4.

## Columns

- **`TYPE`**\
  sys for a clock of the kernel, ptp for one of a device, rtc for a hardware clock, and cpu for the processor time of a process.

- **`ID`**, **`CLOCK`**\
  The number of a clock of the kernel, and its name for programs, such as `CLOCK_MONOTONIC`. The others have no number.

- **`NAME`**\
  The short name, the path of a device, or the number of a process.

- **`TIME`**, **`ISO_TIME`**, **`REL_TIME`**\
  The time in seconds, as a date in UTC, and as years, days, hours, and so on. A year has 365.25 days here.

- **`RESOL`**, **`RESOL_RAW`**\
  The smallest step of the clock, with a unit and in seconds.

- **`NS_OFFSET`**\
  By how many whole seconds the time namespace of lsclocks moves the clock.

## Environment

- **`LSCLOCKS_COLUMNS`**\
  The usual columns, as a list for `-o`.

## Exit status

1 if a clock could not be read, and for a wrong option.

## Related

[date(1)](date.md), [hwclock(8)](hwclock.md), clock\_gettime(2), time\_namespaces(7)

[Manual page](../../userland/man/pages/man1/lsclocks.1) · [All commands](README.md)
