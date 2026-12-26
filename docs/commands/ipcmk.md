<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ipcmk.1. Do not edit it by hand. -->

# ipcmk

Make objects that processes use to communicate.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [6 test cases](../../userland/ipcmk/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Make a segment of 10 MiB that only its owner may use.

```sh
ipcmk -M 10M -p 600
```

Make a semaphore that programs open as /jobs.

```sh
ipcmk -s -n /jobs
```

## Usage

```
ipcmk [OPTION]...
```

Make shared memory, message queues, and semaphores, and print the identifier or the name of each. They stay after this command ends. Remove them with [ipcrm(1)](ipcrm.md).

A System V object gets a random key, which [ipcs(1)](ipcs.md) shows. A POSIX object has the name that you give it. One that exists already is kept, and shared memory then gets the new size.

## Options

- **`-M`**, **`--shmem SIZE`**\
  Make a System V shared memory segment. SIZE takes a suffix: K, M, G, and so on, or KiB, are powers of 1024, and KB of 1000.

- **`-Q`**, **`--queue`**\
  Make a System V message queue.

- **`-S`**, **`--semaphore COUNT`**\
  Make a set of COUNT System V semaphores.

- **`-m`**, **`--posix-shmem SIZE`**\
  Make POSIX shared memory.

- **`-q`**, **`--posix-mqueue`**\
  Make a POSIX message queue. Its name starts with a slash.

- **`-s`**, **`--posix-semaphore`**\
  Make a POSIX semaphore with the value 0.

- **`-n`**, **`--name NAME`**\
  The name of the POSIX objects, which need one.

- **`-p`**, **`--mode MODE`**\
  The permissions, in octal. The default is 0644, and the umask takes its bits away from those of a POSIX object.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Where it works

macOS and FreeBSD have no POSIX message queues here, so `-q` fails. On macOS a name has at most 30 bytes, and shared memory keeps the size that it was made with.

## Related

[ipcrm(1)](ipcrm.md), [ipcs(1)](ipcs.md), [lsipc(1)](lsipc.md)

[Manual page](../../userland/man/pages/man1/ipcmk.1) · [All commands](README.md)
