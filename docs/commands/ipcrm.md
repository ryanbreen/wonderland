<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ipcrm.1. Do not edit it by hand. -->

# ipcrm

Remove System V shared memory, queues or semaphore sets.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [4 test cases](../../userland/ipcrm/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Show the options.

```sh
ipcrm --help
```

Remove the shared memory with this number, as ipcs lists it.

```sh
ipcrm -m 3
```

## Usage

```
ipcrm [OPTION]...
```

Select objects by their identifiers or keys. Check the type and identifier with ipcs first. Removing an object can interrupt processes that depend on it.

## Options

- **`-m ID`**, **`-q ID`**, **`-s ID`**\
  Remove a memory segment, queue or semaphore set by ID.

- **`-M KEY`**, **`-Q KEY`**, **`-S KEY`**\
  Use the key for the corresponding object type. KEY is decimal, octal after a 0, or hexadecimal after 0x, as ipcs shows it.

- **`-a`**, **`--all[=TYPE]`**, **`-v`**\
  Request removal of all accessible objects or limit the request to shm, msg or sem. Report actions with `-v`.

## Where it works

A key has 32 bits, except that a shared memory segment's has 64 on FreeBSD, where all of them must match. macOS publishes no list of the objects, so only an identifier can be given there.

## Related

[ipcs(1)](ipcs.md)

[Manual page](../../userland/man/pages/man1/ipcrm.1) · [All commands](README.md)
