<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/newgidmap.1. Do not edit it by hand. -->

# newgidmap

Set the group ID map of a user namespace.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [5 test cases](../../userland/newgidmap/suite).

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Files](#files) · [Notes](#notes) · [Related](#related)

## Examples

Give a process in a new namespace its group numbers: your own as 0, and a range of others.

```sh
unshare -U sleep 60 &
newgidmap $! 0 1000 1 1 100000 65535
```

## Usage

```
newgidmap pid gid lowergid count [gid lowergid count]...
```

Write the group ID map of the user namespace that process *pid* is in. Each set of three numbers maps *count* IDs: those from *gid* on inside the namespace are those from *lowergid* on outside it. The numbers may be decimal, octal with a leading 0, or hexadecimal with a leading 0x.

newgidmap is installed set-user-ID root, and it checks each request itself:

- The process must belong to the caller, by both user ID and group ID. The command opens `/proc/pid` once, and it checks the owner and writes the map through that one handle, so another process that takes the same number cannot get the map.
- Each set must be the caller's own group ID with a *count* of 1, or lie within the ranges that `/etc/subgid` gives the caller. Ranges that meet count as one.

Anything it cannot check is refused, and then no map is written. The kernel takes a map once for each namespace.

A caller that maps no more than its own group ID has no other group to give away. Then newgidmap first writes `deny` to `/proc/pid/setgroups`, so that no process in the namespace can leave a group whose membership denies it a file.

## Options

- **`--help`**\
  Show the help and exit.

- **`--version`**\
  Show the version and exit.

## Exit status

0 when the map is set, and 1 otherwise.

## Files

- **`/etc/subgid`**\
  The ranges of each user, one a line: *owner*:*start*:*count*, where the owner is a login name or a user ID. A login name made up of digits alone gives no one a range.

- **`/proc/pid/gid_map`**\
  The map.

- **`/proc/pid/setgroups`**\
  Whether processes in the namespace may change their groups.

## Notes

On a kernel without user namespaces there is no such map, and newgidmap says that it cannot open the file.

## Related

[newuidmap(1)](newuidmap.md), [getsubids(1)](getsubids.md), [unshare(1)](unshare.md), subgid(5), user\_namespaces(7)

[Manual page](../../userland/man/pages/man1/newgidmap.1) · [All commands](README.md)
