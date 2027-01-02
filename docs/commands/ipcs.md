<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ipcs.1. Do not edit it by hand. -->

# ipcs

List the System V objects that processes use to communicate.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [10 test cases](../../userland/ipcs/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: yes · Breenix: yes

## Examples

List the shared memory.

```sh
ipcs -m
```

Show the owner and the maker of each object.

```sh
ipcs -c
```

Show the limits with units.

```sh
ipcs -l --human
```

## Usage

```
ipcs [-mqsa] [-c|-l|-p|-t|-u] [-b|--human]
ipcs {-m|-q|-s} -i ID
```

List shared memory segments, message queues, and semaphore sets, with the key, the identifier, the owner, the permissions, and the size of each. [lsipc(1)](lsipc.md) lists the POSIX objects too.

## Options

- **`-m`**, **`--shmems`**, **`-q`**, **`--queues`**, **`-s`**, **`--semaphores`**\
  List only this kind. More than one can be given.

- **`-a`**, **`--all`**\
  List all three kinds, which is the default.

- **`-i`**, **`--id ID`**\
  Show everything about one object of the kind that is given. The kernel shows the values of a semaphore set only to those who may read it.

The last of the next five counts.

- **`-c`**, **`--creator`**\
  Show who made and who owns each object.

- **`-l`**, **`--limits`**\
  Show the limits of the system. Sizes of shared memory are in KiB.

- **`-p`**, **`--pid`**\
  Show the process that made a segment and the last to use it, and the last to write to a queue and to read from it.

- **`-t`**, **`--time`**\
  Show when an object was used and changed.

- **`-u`**, **`--summary`**\
  Show how much is in use.

- **`-b`**, **`--bytes`**\
  Show all sizes in bytes.

- **`--human`**\
  Show sizes with a unit.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Where it works

On FreeBSD the objects come from kern.ipc in sysctl(3). A segment's key has 64 bits there, and one that needs more than 32 is shown in full. FreeBSD does not say how much of a shared memory segment is resident or swapped, so `-u` shows those as unknown once a segment exists. macOS publishes no list of the objects, so ipcs fails.

## Related

[ipcmk(1)](ipcmk.md), [ipcrm(1)](ipcrm.md), [lsipc(1)](lsipc.md)

[Manual page](../../userland/man/pages/man1/ipcs.1) · [All commands](README.md)
