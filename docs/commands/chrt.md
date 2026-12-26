<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chrt.1. Do not edit it by hand. -->

# chrt

Run a command with a scheduling policy, or show or change that of a process.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 14 of its [15 test cases](../../userland/chrt/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

See the policy of a process.

```sh
chrt -p 1234
```

Make a backup when nothing else wants the processor.

```sh
chrt -i 0 tar -czf /backup/home.tar.gz /home
```

Give a process 5 of every 20 milliseconds, within the first 10.

```sh
chrt -d -T 5000000 -D 10000000 -P 20000000 -p 0 1234
```

## Usage

```
chrt [OPTION]... PRIORITY COMMAND [ARG]...
```

The kernel gives each process its time on a processor by a policy. chrt runs COMMAND with the policy of the options, or gives it to the process PID, or shows what policy PID has.

With the real-time policies, `-f` and `-r`, PRIORITY is 1 to 99, and a process that has more of it goes first. Everything ordinary waits until all of them are idle, so a process that never waits can stop the whole system. For the other policies PRIORITY is 0, and a COMMAND can follow without it.

## Options

- **`-o`**, **`--other`**\
  The ordinary policy.

- **`-b`**, **`--batch`**\
  For long work that nobody waits for.

- **`-i`**, **`--idle`**\
  Only when almost nothing else wants to run.

- **`-r`**, **`--rr`**\
  Real time, in turns with others of the same priority. This is the policy without an option.

- **`-f`**, **`--fifo`**\
  Real time, without turns.

- **`-d`**, **`--deadline`**\
  Real time by a promise: in each period of `-P` nanoseconds, the process gets `-T` nanoseconds, and gets them within `-D` nanoseconds of the start. It goes before `-f` and `-r`.

- **`-e`**, **`--ext`**\
  As a scheduler that was loaded into the kernel decides (`sched_ext`).

- **`-T`**, **`--sched-runtime NS`**\
  For `-d`, the time to run in each period. For `-o` and `-b`, how long the process runs at a stretch, which Linux keeps between 100,000 and 100,000,000 nanoseconds.

- **`-D`**, **`--sched-deadline NS`**\
  For `-d`, when that time has to be over. It is the period if it is not given.

- **`-P`**, **`--sched-period NS`**\
  For `-d`, how long a period is. It is the deadline if it is not given.

- **`-R`**, **`--reset-on-fork`**\
  Give the children of the process the ordinary policy.

- **`-p`**, **`--pid`**\
  Act on a process that runs. PID is the last word of the command line, and 0 is chrt itself.

- **`-a`**, **`--all-tasks`**\
  Act on every thread of the process.

- **`-v`**, **`--verbose`**\
  Show the policy that a process had, and the new one.

- **`-m`**, **`--max`**\
  Show the lowest and highest priority of each policy, and end.

- **`-h`**, **`--help`**\
  Show a summary.

- **`-V`**, **`--version`**\
  Show the release.

Of several policies the last one counts.

## Limits

`-U` (`--clamp-min`), `-X` (`--clamp-max`), `-G` (`--reclaim-grub`), and `-O` (`--deadline-overrun`) are refused. [uclampset(1)](uclampset.md) sets the clamps.

`-e` and a COMMAND without PRIORITY are of util-linux 2.42.4. Debian 13 has 2.41.5, which refuses both. In 2.42.4 a policy with `-p` and only a PID sets that policy. Here, as in 2.41.5, it shows the one that the process has. `-m` leaves out the policy of `-e`, whose only priority is 0.

With `-a` and a PID that does not exist, the original says nothing and ends with status 0. This says so, and ends with status 1.

More than one PID is an error. The original changes the last one, and says nothing of the others.

With `-v` and a COMMAND, the original reports the new policy on a terminal, and loses the report when its output goes to a file or a pipe. Here it is there in each case.

## Exit status

1 when something failed, 126 when COMMAND could not be run, 127 when it was not found, and otherwise the status of COMMAND.

## Where it works

Linux tells the runtime of an ordinary process since 6.12. An older one has no such line.

FreeBSD has the FIFO, round robin, and normal policies only, and no reset on fork. Asking for another policy fails, and `-m` says that it is not supported. Only root may change a policy there. macOS has none of these calls, so chrt fails.

## Related

[taskset(1)](taskset.md), [nice(1)](nice.md), [uclampset(1)](uclampset.md)

[Manual page](../../userland/man/pages/man1/chrt.1) · [All commands](README.md)
