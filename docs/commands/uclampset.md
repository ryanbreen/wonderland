<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/uclampset.1. Do not edit it by hand. -->

# uclampset

Show or change the utilization clamps of tasks.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [12 test cases](../../userland/uclampset/suite).

## Examples

Keep a build from asking for the full speed of the processor.

```sh
uclampset -M 512 make
```

Set the least and the most that a running process asks for.

```sh
uclampset -m 200 -M 700 -p 1234
```

Show the limits of the system.

```sh
uclampset -s
```

## Usage

```
uclampset [options] {-p pid | -s}
uclampset {-m value | -M value} [options] command [argument...]
```

A kernel with utilization clamps chooses a CPU's speed from how busy a task seems to be. A task's clamps are the least and the most busy it is taken to be. A high minimum keeps a task on a fast CPU, and a low maximum keeps it from asking for one.

Set the clamps of a task or of the system, or run *command* with them. With `-p` or `-s` and no value, show the clamps. Options end at the command, whose own options follow it.

A *value* is from 0 to 1024, or `-1` for the system's default. A clamp that is not given keeps its value.

## Options

- **`-m value`**\
  Set the minimum.

- **`-M value`**\
  Set the maximum.

- **`-a`**, **`--all-tasks`**\
  With `-p`, act on every thread of the process.

- **`-p`**, **`--pid pid`**\
  Act on this task. 0 is uclampset itself.

- **`-s`**, **`--system`**\
  Act on the system's limits, `/proc/sys/kernel/sched_util_clamp_min` and `sched_util_clamp_max`.

- **`-R`**, **`--reset-on-fork`**\
  Along with a new value, give the task's children the default clamps.

- **`-v`**, **`--verbose`**\
  Show the clamps after a change.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

The command's status once it runs; 1 when an option or the change is refused; 126 when the command cannot be run, and 127 when it is not found.

## Notes

Breenix has no utilization clamps. It reports a task's clamps as 0 and 1024, refuses a change with "Operation not supported", and has no system limits.

## Related

sched\_setattr(2), [chrt(1)](chrt.md), [taskset(1)](taskset.md)

[Manual page](../../userland/man/pages/man1/uclampset.1) · [All commands](README.md)
