<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nsenter.1. Do not edit it by hand. -->

# nsenter

Run a program in the namespaces of another process.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [23 test cases](../../userland/nsenter/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Namespaces](#namespaces) · [Notes](#notes) · [Exit status](#exit-status) · [Related](#related)

## Examples

Start a shell in all of the namespaces of a process.

```sh
nsenter -t 1234 -a sh
```

See which ports are open in its network.

```sh
nsenter -t 1234 -n ss -tln
```

## Usage

```
nsenter [options] [PROGRAM [ARGUMENT]...]
```

Enter namespaces, then run a program in them, or `$SHELL` (`/bin/sh` by default) when none is named. Each namespace is that of the target process (`-t`), or the one that =FILE names, such as a mount that [unshare(1)](unshare.md) made.

## Options

- **`-t`**, **`--target PID`**\
  The target process.

- **`-S`**, **`--setuid UID|follow`**, **`-G`**, **`--setgid GID|follow`**\
  Run with this ID, or with the target's. In a user namespace the default is 0. `--setgid` also clears the supplementary groups.

- **`--preserve-credentials`**\
  Keep the user and group IDs in a user namespace.

- **`--keep-caps`**\
  Keep the capabilities of the user namespace in the program, whatever its user ID.

- **`-r`**, **`--root[=DIR]`**\
  Set the root directory, by default the target's.

- **`-w`**, **`--wd[=DIR]`**\
  Set the working directory, by default the target's. DIR is opened before the namespaces are entered.

- **`-W`**, **`--wdns=DIR`**\
  Set the working directory to DIR as it is inside the namespaces.

- **`-e`**, **`--env`**\
  Use the environment of the target.

- **`-F`**, **`--no-fork`**\
  Do not start the program as a child. A PID namespace holds only children of the process that enters it, so by default nsenter forks for one.

- **`-c`**, **`--join-cgroup`**\
  Move to the cgroup of the target.

- **`-Z`**, **`--follow-context`**\
  Run in the SELinux context of the target. This changes nothing on a kernel that does not run SELinux, and fails if `/proc/filesystems` cannot tell.

- **`-h`**, **`--help`**\
  Show a summary of the options and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Namespaces

- **`-a`**, **`--all`**\
  Every namespace of the target that differs from the caller's own. This needs `/proc`, and fails without it.

- **`-m`**, **`--mount[=FILE]`**\
  The mount namespace.

- **`-u`**, **`--uts[=FILE]`**\
  The UTS namespace: host name and domain name.

- **`-i`**, **`--ipc[=FILE]`**\
  The IPC namespace: System V IPC and POSIX message queues.

- **`-n`**, **`--net[=FILE]`**\
  The network namespace.

- **`-p`**, **`--pid[=FILE]`**\
  The PID namespace.

- **`-U`**, **`--user[=FILE]`**\
  The user namespace.

- **`-C`**, **`--cgroup[=FILE]`**\
  The cgroup namespace.

- **`-T`**, **`--time[=FILE]`**\
  The time namespace.

- **`-N`**, **`--net-socket FD`**\
  The network namespace of the target's socket with this descriptor.

- **`--user-parent`**\
  With `--user`, the parent of that user namespace. Without it, the parent of the user namespace that owns the first other namespace given.

## Notes

Entering a namespace needs the `CAP_SYS_ADMIN` capability in the user namespace that owns it. nsenter enters a user namespace last, or first when the caller needs its capabilities for the others.

## Exit status

The program's own status. 1 when nsenter fails, 126 when the program cannot be run, and 127 when it is not found.

## Related

[unshare(1)](unshare.md), [lsns(8)](lsns.md), [getino(1)](getino.md), setns(2), namespaces(7)

[Manual page](../../userland/man/pages/man1/nsenter.1) · [All commands](README.md)
