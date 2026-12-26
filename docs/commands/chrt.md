<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chrt.1. Do not edit it by hand. -->

# chrt

Query scheduling policy or run under a chosen policy.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 3 of its [6 test cases](../../userland/chrt/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** The deadline policy (`-d`), with its options `-T`, `-P`, and `-D`.
>
> **Limits:** Deadline (`-d`), extended scheduling (`-e`), runtime (`-T`), deadline (`-D`), period (`-P`), utilization clamps (`-U` and `-X`), reclaim (`-G`) and overrun (`-O`) are refused because they require `sched_setattr`.

## Examples

List the scheduling policies and their priorities.

```sh
chrt -m
```

## Usage

```
chrt [OPTION]... PRIORITY COMMAND [ARG]...
```

Start a program with the chosen policy and priority. Round robin is the default. Use `-m` to see the permitted priority interval for each policy.

## Options

- **`-f`**, **`-r`**, **`-o`**, **`-b`**, **`-i`**\
  Choose FIFO, round robin, normal, batch or idle. Selecting more than one policy fails.

- **`-p`**, **`-a`**\
  Use `-p` PID to query or `-p` PRIORITY PID to set a running process. Include all its threads with `-a`.

- **`-R`**, **`-v`**\
  Request a reset on fork or report the scheduling settings.

## Where it works

FreeBSD has the FIFO, round robin, and normal policies only, and no reset on fork. Asking for another policy fails, and `-m` says that it is not supported. Only root may change a policy there. macOS has none of these calls, so chrt fails.

## Related

[taskset(1)](taskset.md), [nice(1)](nice.md)

[Manual page](../../userland/man/pages/man1/chrt.1) · [All commands](README.md)
