<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ionice.1. Do not edit it by hand. -->

# ionice

Read or assign I/O priority.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [11 test cases](../../userland/ionice/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** The kernel decides what a priority does. Breenix records it without changing how block requests are weighted, and on Linux it depends on the I/O scheduler.

## Examples

Show the I/O priority of process 1.

```sh
ionice -p 1
```

## Usage

```
ionice [OPTION]... [COMMAND [ARG]...]
```

With no options show the current I/O priority. Select existing tasks to query or change them, or give a command to launch with the selected settings.

## Options

- **`-c CLASS`**, **`-n LEVEL`**\
  Choose 0 for none, 1 for realtime, 2 for best effort or 3 for idle. Levels run from 0 (highest) through 7. The default level is 4.

- **`-p PID`**, **`-P GROUP`**, **`-u UID`**\
  Choose processes, process groups or numeric user IDs.

- **`-t`**, **`--ignore`**\
  Continue when setting the priority fails.

## Where it works

Linux and Breenix have I/O priorities. macOS and FreeBSD have none, so there ionice says that the operation is not supported.

## Related

[nice(1)](nice.md), [renice(1)](renice.md)

[Manual page](../../userland/man/pages/man1/ionice.1) · [All commands](README.md)
