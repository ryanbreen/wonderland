<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ipcrm.1. Do not edit it by hand. -->

# ipcrm

Remove objects that processes use to communicate.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [9 test cases](../../userland/ipcrm/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Remove the shared memory with this number, as ipcs lists it.

```sh
ipcrm -m 3
```

Remove all System V message queues, and say which.

```sh
ipcrm -v --all=msg
```

Remove a POSIX semaphore.

```sh
ipcrm --posix-semaphore /jobs
```

## Usage

```
ipcrm [OPTION]...
ipcrm {shm|msg|sem} ID...
```

Remove System V objects by identifier or key, and POSIX objects by name. Look at them with [ipcs(1)](ipcs.md) or [lsipc(1)](lsipc.md) first. A process that uses a queue or a semaphore set fails once it is gone, while shared memory stays until its last user lets go of it.

## Options

- **`-m`**, **`--shmem-id ID`**, **`-q`**, **`--queue-id ID`**, **`-s`**, **`--semaphore-id ID`**\
  Remove the segment, queue, or semaphore set with this identifier.

- **`-M`**, **`--shmem-key KEY`**, **`-Q`**, **`--queue-key KEY`**, **`-S`**, **`--semaphore-key KEY`**\
  The same by key. KEY is decimal, octal after a 0, or hexadecimal after 0x, as ipcs shows it.

- **`--posix-shmem NAME`**, **`--posix-mqueue NAME`**, **`--posix-semaphore NAME`**\
  Remove the POSIX object with this name. The name of a queue starts with a slash.

- **`-a`**, **`--all[=KIND]`**\
  Remove every object that you may remove, or every one of a KIND: shm, msg, or sem for System V, and pshm, pmsg, or psem for POSIX. This comes after all other options, and when it is given more than once, only the last one counts.

- **`-v`**, **`--verbose`**\
  Say what is removed. This counts for the options after it, and for `-a`.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Notes

All that is in `/dev/shm` counts as POSIX shared memory, except directories and what has a name that starts with sem. and so belongs to semaphores. A POSIX semaphore that you may not use, and a queue that you may not read, are left out of `-a` without a word. So is shared memory with such a name, which `--posix-shmem` removes, unless it has the size and the contents of a semaphore: then nothing tells the two apart, and it is removed as one. The original takes other files with such a name for semaphores too. It also ends at a directory.

A character that could move the cursor is shown as \\xHH in the name of a POSIX object. The original writes it as it is.

A key or an identifier with too many digits is refused, where the original drops the digits that do not fit, and can remove an object that you did not name.

## Where it works

A key has 32 bits, except that a shared memory segment's has 64 on FreeBSD, where all of them must match. macOS publishes no list of the objects, so `-a` fails there. FreeBSD shows no list of the POSIX objects, so `-a` leaves them. Neither has POSIX message queues here.

## Related

[ipcmk(1)](ipcmk.md), [ipcs(1)](ipcs.md), [lsipc(1)](lsipc.md)

[Manual page](../../userland/man/pages/man1/ipcrm.1) · [All commands](README.md)
