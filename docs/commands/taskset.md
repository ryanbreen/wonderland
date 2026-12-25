<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/taskset.1. Do not edit it by hand. -->

# taskset

Inspect or set CPU affinity.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 6 of its [8 test cases](../../userland/taskset/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** MASK and a CPU list select among the first 64 processors only. A higher number in a list is left out, and a longer mask is refused. The affinity that `-p` shows covers every processor.

## Examples

Show which processors process 1 may use.

```sh
taskset -cp 1
```

## Usage

```
taskset [OPTION]... MASK COMMAND [ARG]...
```

Start COMMAND on the CPUs selected by MASK. A hexadecimal mask uses its low bit for CPU zero. A mask selecting no usable CPU fails.

## Options

- **`-p`**, **`--pid`**\
  Use `-p` PID to read the current mask or `-p` MASK PID to change it.

- **`-c`**, **`--cpu-list`**\
  Use comma-separated CPU numbers or ranges. A stride after a colon selects every Nth CPU, so 0-6:2 selects 0, 2, 4 and 6.

- **`-a`**, **`--all-tasks`**\
  Include the threads of the selected process.

## Where it works

Linux and Breenix use sched\_setaffinity(2). FreeBSD uses cpuset\_setaffinity(2), and a processor that the machine lacks is left out of MASK there too. macOS has no processor affinity, so taskset fails.

## Related

[lscpu(1)](lscpu.md), [nproc(1)](nproc.md), [chrt(1)](chrt.md)

[Manual page](../../userland/man/pages/man1/taskset.1) · [All commands](README.md)
