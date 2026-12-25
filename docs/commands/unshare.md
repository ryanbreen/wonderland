<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unshare.1. Do not edit it by hand. -->

# unshare

Run a program in new namespaces.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [36 test cases](../../userland/unshare/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Namespaces](#namespaces) · [User namespaces](#user-namespaces) · [Other options](#other-options) · [Notes](#notes) · [Exit status](#exit-status) · [Related](#related)

## Examples

Run a program that sees only its own processes, without being root.

```sh
unshare -r -p -f --mount-proc ps
```

Keep a namespace for host names in a file, with a host name of its own.

```sh
unshare --uts=/root/uts sh -c 'hostname inner'
```

Look into it later.

```sh
nsenter --uts=/root/uts hostname
```

## Usage

```
unshare [options] [PROGRAM [ARGUMENT]...]
```

Make new namespaces, then run a program in them, or `$SHELL` (`/bin/sh` by default) when none is named. Everything outside the chosen namespaces stays shared.

A namespace ends with its last process. With =FILE after a long option, an existing file, unshare mounts the namespace there, which keeps it until [umount(8)](umount.md). [nsenter(1)](nsenter.md) enters it again. The file for a mount namespace has to be on a mount with private propagation.

## Namespaces

- **`-m`**, **`--mount[=FILE]`**\
  The mount namespace.

- **`-u`**, **`--uts[=FILE]`**\
  The UTS namespace: host name and domain name.

- **`-i`**, **`--ipc[=FILE]`**\
  The IPC namespace: System V IPC and POSIX message queues.

- **`-n`**, **`--net[=FILE]`**\
  The network namespace.

- **`-p`**, **`--pid[=FILE]`**\
  The PID namespace. Only the children of unshare are in it, so use `--fork`.

- **`-U`**, **`--user[=FILE]`**\
  The user namespace.

- **`-C`**, **`--cgroup[=FILE]`**\
  The cgroup namespace.

- **`-T`**, **`--time[=FILE]`**\
  The time namespace.

## User namespaces

- **`-r`**, **`--map-root-user`**\
  Map the caller's user and group to root, which gives the program every capability inside. Implies `--user` and `--setgroups=deny`.

- **`-c`**, **`--map-current-user`**\
  Map the caller's user and group to themselves. Implies `--user` and `--setgroups=deny`.

- **`--map-user USER`**, **`--map-group GROUP`**\
  Map the caller to this user or group, a name or a number.

- **`--map-users IDS`**, **`--map-groups IDS`**\
  Map a range: INNER:OUTER:COUNT. auto maps the caller's range in `/etc/subuid` or `/etc/subgid` from 0 on, subids maps it to itself, and all maps every ID to itself. These can be repeated, and need [newuidmap(1)](newuidmap.md) and [newgidmap(1)](newgidmap.md) unless the caller is root.

- **`--map-auto`**, **`--map-subids`**\
  Both of `--map-users` and `--map-groups`, with auto or with subids.

- **`--setgroups allow|deny`**\
  Let setgroups(2) work in the user namespace, or not. An ordinary user can map a group only with deny.

- **`--keep-caps`**\
  Keep the capabilities of the user namespace in the program, whatever its user ID.

## Other options

- **`-f`**, **`--fork`**\
  Run the program as a child, and end as it ends.

- **`--kill-child[=SIGNAL]`**\
  Send the child SIGNAL, KILL by default, when unshare ends. Implies `--fork`.

- **`--mount-proc[=DIR]`**\
  Mount proc(5) on DIR, `/proc` by default, before the program runs. Implies `--mount`.

- **`--mount-binfmt[=DIR]`**\
  Mount `binfmt_misc` on DIR, `/proc/sys/fs/binfmt_misc` by default. Implies `--mount` and `--user`.

- **`-l`**, **`--load-interp RULE`**\
  Register an interpreter in the namespace's `binfmt_misc`. Implies `--mount-binfmt`.

- **`--propagation MODE`**\
  The propagation of the mounts in a new mount namespace: private (the default), shared, slave, or unchanged.

- **`--monotonic SECONDS`**, **`--boottime SECONDS`**\
  Offset a clock of the time namespace. This needs `--time`.

- **`-R`**, **`--root DIR`**\
  Run the program with DIR as its root directory.

- **`-w`**, **`--wd DIR`**\
  Run the program in DIR.

- **`-S`**, **`--setuid UID`**\
  Run the program with this user ID.

- **`-G`**, **`--setgid GID`**\
  Run the program with this group ID and no supplementary groups.

- **`-h`**, **`--help`**\
  Show a summary of the options and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Notes

Without `--user`, each namespace needs the `CAP_SYS_ADMIN` capability.

A user ID, a group ID, or a mapping that is out of range is refused.

## Exit status

The program's own status. 1 when unshare fails, 126 when the program cannot be run, and 127 when it is not found. With `--fork`, unshare ends by the signal that ended the child.

## Related

[nsenter(1)](nsenter.md), [lsns(8)](lsns.md), [setpriv(1)](setpriv.md), unshare(2), namespaces(7), user\_namespaces(7)

[Manual page](../../userland/man/pages/man1/unshare.1) · [All commands](README.md)
