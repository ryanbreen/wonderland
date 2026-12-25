<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ipcs.1. Do not edit it by hand. -->

# ipcs

Inspect System V interprocess communication objects.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [9 test cases](../../userland/ipcs/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

List the shared memory.

```sh
ipcs -m
```

## Usage

```
ipcs [OPTION]...
```

List visible shared memory segments, message queues and semaphore sets. Use the identifier column when asking for details about one object.

## Options

- **`-m`**, **`-q`**, **`-s`**, **`-a`**\
  Select memory, queues, semaphores or all types.

- **`-i ID`**\
  Inspect a specific identifier of the selected type.

- **`-c`**, **`-l`**, **`-p`**, **`-t`**, **`-u`**\
  Show creator information, limits, process IDs, times or a usage summary.

- **`-b`**, **`--human`**\
  Display byte counts directly or use scaled units.

## Where it works

On FreeBSD the objects come from kern.ipc in sysctl(3). A segment's key has 64 bits there, and one that needs more than 32 is shown in full. FreeBSD does not say how much of a shared memory segment is resident or swapped, so `-u` shows those as unknown once a segment exists. macOS publishes no list of the objects, so ipcs fails.

## Related

[ipcrm(1)](ipcrm.md)

[Manual page](../../userland/man/pages/man1/ipcs.1) · [All commands](README.md)
