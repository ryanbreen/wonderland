<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsipc.1. Do not edit it by hand. -->

# lsipc

List IPC objects and the limits on them.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 10 of its [13 test cases](../../userland/lsipc/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: only System V objects · Breenix: yes

> [!NOTE]
> See [Differences](#differences) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Differences](#differences) · [Kinds](#kinds) · [Columns](#columns) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

List the shared memory, with the command that made each piece.

```sh
lsipc -m -o ID,SIZE,COMMAND
```

Show the limits for semaphores.

```sh
lsipc -s -g
```

## Usage

```
lsipc [options]
```

List the System V or POSIX interprocess communication (IPC) objects of one kind. Without a kind, list the limits of the system on all kinds, and how much of each is in use. Operands are ignored.

POSIX objects are the files that Linux shows in `/dev/shm` and `/dev/mqueue`. A queue or a semaphore is listed when the caller may read it. As with util-linux, everything in `/dev/shm` but the semaphores counts as shared memory, also a directory or a named pipe.

## Options

- **`-i`**, **`--id ID`**\
  Show one System V object in full, with each value on a line of its own. For a semaphore set, show each semaphore too: its value, the processes that wait for more or for zero, and the last process to change it. A negative ID lists every object.

- **`-N`**, **`--name NAME`**\
  Show one POSIX object in full. Give the name as the list shows it. A message queue's starts with a slash.

- **`-b`**, **`--bytes`**\
  Print sizes in bytes, not with a unit such as K or M.

- **`-c`**, **`--creator`**\
  Add the user and group IDs of the creator, and for a System V object, those of the owner.

- **`-t`**, **`--time`**\
  Add the times of a System V object.

- **`-o`**, **`--output LIST`**\
  Print these columns, named with commas between them. +LIST adds columns to the usual ones. Only one of `-c`, `-o`, and `-t` can be given.

- **`-P`**, **`--numeric-perms`**\
  Print the permissions as an octal number.

- **`--time-format TYPE`**\
  Print times as short, full, or iso. A short time is the time of day today, the day in this year, or the day with its year. A list has short times unless this option is given, and a single object has full ones.

- **`-l`**, **`--list`**\
  Print a table, also with `-i` or `-N`.

- **`-J`**, **`--json`**\
  Print JSON.

- **`-e`**, **`--export`**\
  Print each object on a line, as `NAME="value"` pairs.

- **`-n`**, **`--newline`**\
  Print each `NAME="value"` pair on a line of its own.

- **`-r`**, **`--raw`**\
  Print the values without alignment.

- **`-y`**, **`--shell`**\
  Name the columns so that a shell takes them for variables: USE% becomes `USE_PCT`.

- **`--noheadings`**\
  Leave out the headings.

- **`--notruncate`**\
  Do not cut COMMAND where the terminal is too narrow.

- **`-h`**, **`--help`**\
  Show a summary of the options and the columns, and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Differences

These differ from util-linux on purpose:

- `-i` is refused with POSIX objects, and `-N` with System V objects. util-linux then ignores the ID or the name and shows the first object.
- Two different kinds are always refused, where util-linux mixes some of them into one table.
- `-o` takes every column that the kind has. util-linux refuses SIZE, USEDBYTES, MSGS, and SVAL for POSIX objects.
- `-P` applies to message queues too, for which util-linux leaves PERMS empty.
- CGID and CGROUP of a segment are the group of its creator. util-linux shows the creator's user ID there.
- SHMALL counts the pages that the kernel has set aside, also for the part of a page at the end of a segment.
- A list without objects keeps its name in JSON.
- `-S` lists a semaphore that the caller may read but not write.

## Kinds

- **`-m`**, **`--shmems`**\
  System V shared memory segments.

- **`-M`**, **`--posix-shmems`**\
  POSIX shared memory objects.

- **`-q`**, **`--queues`**\
  System V message queues.

- **`-Q`**, **`--posix-mqueues`**\
  POSIX message queues.

- **`-s`**, **`--semaphores`**\
  System V semaphore sets.

- **`-S`**, **`--posix-semaphores`**\
  POSIX named semaphores.

- **`-g`**, **`--global`**\
  The limits, which is the default. With one of the kinds above, print only its limits.

## Columns

- **`KEY`**, **`ID`**\
  Of a System V object. The key is 0x00000000 for a private object, and for a segment that has been removed.

- **`NAME`**\
  Of a POSIX object.

- **`OWNER`**, **`PERMS`**\
  The owner's name, or the user ID when it has no name, and the permissions.

- **`CUID`**, **`CUSER`**, **`CGID`**, **`CGROUP`**\
  The user and the group of the creator, as numbers and as names. For a POSIX object, they are those of its file.

- **`UID`**, **`USER`**, **`GID`**, **`GROUP`**\
  The user and the group of the owner of a System V object.

- **`CTIME`**, **`MTIME`**\
  The last change to a System V object, and the last action on a POSIX object.

- **`SIZE`**\
  The size of a segment.

- **`NATTCH`**, **`ATTACH`**, **`DETACH`**\
  How many times a segment is attached, and when it was last attached and detached.

- **`STATUS`**\
  `dest` when the segment goes with its last user, and `locked` when it stays in memory.

- **`CPID`**, **`COMMAND`**, **`LPID`**\
  The process that created a segment, its command line while it runs, and the last process to attach or detach it.

- **`USEDBYTES`**, **`MSGS`**\
  What a queue holds.

- **`SEND`**, **`RECV`**, **`LSPID`**, **`LRPID`**\
  When a queue last took and gave a message, and the processes that did so.

- **`NSEMS`**, **`OTIME`**\
  How many semaphores a set has, and the time of the last operation.

- **`SVAL`**\
  The value of a POSIX semaphore.

- **`RESOURCE`**, **`DESCRIPTION`**, **`LIMIT`**, **`USED`**, **`USE%`**\
  A limit and its use. A dash stands for what the system does not count or publish. As with util-linux, the use of MQUMNI counts the POSIX queues that the caller may read. For all queues of the system, ask as root.

## Exit status

0 on success, also when no object has the given ID or name, and 1 on an error.

## Where it works

On FreeBSD the System V objects come from kern.ipc in sysctl(3), and a segment's key that needs more than 32 bits is shown in full.

FreeBSD and macOS do not show POSIX objects as files, so for each kind of them lsipc says that it cannot open their directory. The number and the limits of POSIX message queues are a `-` on both. macOS publishes no list of System V objects either, so there lsipc fails for them, for their limits, and for the overview of all limits.

## Related

[ipcs(1)](ipcs.md), [ipcmk(1)](ipcmk.md), [ipcrm(1)](ipcrm.md), shm\_overview(7), sem\_overview(7), mq\_overview(7), sysvipc(7)

[Manual page](../../userland/man/pages/man1/lsipc.1) · [All commands](README.md)
