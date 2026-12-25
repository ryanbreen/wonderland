<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/newuidmap.1. Do not edit it by hand. -->

# newuidmap

Set the user ID map of a user namespace.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [5 test cases](../../userland/newuidmap/suite).

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Files](#files) · [Notes](#notes) · [Related](#related)

## Examples

A user with the ID 1000 and the line `alice:100000:65536` in `/etc/subuid` can be root in a new namespace, with 65535 more IDs:

```sh
unshare -U sleep 60 &
newuidmap $! 0 1000 1 1 100000 65535
```

## Usage

```
newuidmap pid uid loweruid count [uid loweruid count]...
```

Write the user ID map of the user namespace that process *pid* is in. Each set of three numbers maps *count* IDs: those from *uid* on inside the namespace are those from *loweruid* on outside it. The numbers may be decimal, octal with a leading 0, or hexadecimal with a leading 0x.

The kernel lets an ordinary user map only that user's own ID. newuidmap is installed set-user-ID root to map more, and it checks each request itself:

- The process must belong to the caller, by both user ID and group ID. The command opens `/proc/pid` once, and it checks the owner and writes the map through that one handle, so another process that takes the same number cannot get the map.
- Each set must be the caller's own user ID with a *count* of 1, or lie within the ranges that `/etc/subuid` gives the caller. Ranges that meet count as one.

Anything it cannot check is refused, and then no map is written. The kernel takes a map once for each namespace.

## Options

- **`--help`**\
  Show the help and exit.

- **`--version`**\
  Show the version and exit.

## Exit status

0 when the map is set, and 1 otherwise.

## Files

- **`/etc/subuid`**\
  The ranges of each user, one a line: *owner*:*start*:*count*, where the owner is a login name or a user ID. A login name made up of digits alone gives no one a range.

- **`/proc/pid/uid_map`**\
  The map.

## Notes

On a kernel without user namespaces there is no such map, and newuidmap says that it cannot open the file.

## Related

[newgidmap(1)](newgidmap.md), [getsubids(1)](getsubids.md), [unshare(1)](unshare.md), subuid(5), user\_namespaces(7)

[Manual page](../../userland/man/pages/man1/newuidmap.1) · [All commands](README.md)
