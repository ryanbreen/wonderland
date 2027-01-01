<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/lsns.8. Do not edit it by hand. -->

# lsns

List namespaces.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [24 test cases](../../userland/lsns/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

## Examples

List the network namespaces, and where each one is kept as a file.

```sh
lsns -t net -o NS,PID,NSFS
```

## Usage

```
lsns [options] [NAMESPACE]
```

List the namespaces that the processes in `/proc` belong to, along with those that a mount or a child namespace keeps. With NAMESPACE, an inode number, list the processes in that namespace.

An ordinary user sees only the processes whose namespaces it may read (ptrace(2)).

## Options

- **`-J`**, **`--json`**\
  Print JSON.

- **`-l`**, **`--list`**\
  Print a plain list in place of a tree.

- **`-n`**, **`--noheadings`**\
  Leave out the headings.

- **`-o`**, **`--output LIST`**\
  Print these columns, named with commas between them. +LIST adds columns to the usual ones.

- **`--output-all`**\
  Print every column.

- **`-P`**, **`--persistent`**\
  Print only namespaces without a process.

- **`-p`**, **`--task PID`**\
  Print only the namespaces of this process.

- **`-Q`**, **`--filter EXPR`**\
  Print only the rows that match an expression, such as 'TYPE == "net" and NPROCS > 1'. [lsfd(1)](lsfd.md) describes the language.

- **`-r`**, **`--raw`**\
  Print the values without alignment.

- **`-u`**, **`--notruncate`**\
  Accepted. No column is ever cut short.

- **`-W`**, **`--nowrap`**\
  Print the values of NSFS with a comma between them, not on lines of their own.

- **`-t`**, **`--type TYPE`**\
  Print only this type: mnt, net, ipc, user, pid, uts, cgroup, or time. This option can be repeated.

- **`-T`**, **`--tree[=RELATION]`**\
  Draw a tree. RELATION is owner (the default), parent, or process.

- **`-H`**, **`--list-columns`**\
  List the columns.

- **`-h`**, **`--help`**\
  Show a summary of the options and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Columns

- **`NS`**\
  Inode number of the namespace.

- **`TYPE`**\
  Its type.

- **`PATH`**\
  A path to it under `/proc`.

- **`NPROCS`**\
  The number of processes in it.

- **`PID`**, **`PPID`**, **`COMMAND`**, **`UID`**, **`USER`**\
  Its process with the lowest PID, with the parent, command line, and user of that process.

- **`NETNSID`**\
  The ID that the caller's network namespace has for it.

- **`NSFS`**\
  Where it is mounted.

- **`PNS`**, **`ONS`**\
  Its parent and its owner.

## Exit status

0 on success, and 1 on an error or when NAMESPACE is not found.

## Related

[nsenter(1)](nsenter.md), [unshare(1)](unshare.md), [getino(1)](getino.md), [lsfd(1)](lsfd.md), namespaces(7), ioctl\_nsfs(2)

[Manual page](../../userland/man/pages/man8/lsns.8) · [All commands](README.md)
