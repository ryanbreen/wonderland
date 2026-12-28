<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/lslocks.8. Do not edit it by hand. -->

# lslocks

List the locks that processes have on files.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 6 of its [8 test cases](../../userland/lslocks/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Columns](#columns) · [Where it works](#where-it-works) · [Related](#related)

## Examples

See who holds up a package manager.

```sh
lslocks -o COMMAND,PID,PATH | grep dpkg
```

See every process that keeps a lock.

```sh
lslocks -o PID,PATH,HOLDERS
```

## Usage

```
lslocks [OPTION]...
```

A process locks a file so that others wait for it, or give up. lslocks lists the locks that the kernel knows of, the newest first, with the process, the file, and the part of the file.

## Options

- **`-b`**, **`--bytes`**\
  Show sizes in bytes, and not with a unit such as 4.9K.

- **`-i`**, **`--noinaccessible`**\
  Leave out the locks on files that you may not see.

- **`-J`**, **`--json`**\
  Write JSON.

- **`-n`**, **`--noheadings`**\
  Leave out the column names.

- **`-o`**, **`--output LIST`**\
  Show the columns that LIST names, with a comma between them. With a + before them, show them after the usual ones, which are COMMAND, PID, TYPE, SIZE, MODE, M, START, END, and PATH.

- **`--output-all`**\
  Show every column.

- **`-p`**, **`--pid PID`**\
  Show only the locks of this process.

- **`-r`**, **`--raw`**\
  Separate the values with one space, and write a space in a name as \\x20.

- **`-u`**, **`--notruncate`**\
  Show the whole path. Otherwise a path that is too long for the terminal is cut.

- **`-H`**, **`--list-columns`**\
  List the columns, with the type that each has in JSON. This works with `-J` and `-r` too.

- **`-h`**, **`--help`**\
  Show a summary.

- **`-V`**, **`--version`**\
  Show the release.

## Limits

Only root sees the files of other users. For anyone else SIZE and HOLDERS are empty, and PATH is where the file system is mounted, followed by three dots, or empty for one that is mounted nowhere in sight, as the files of the host are in a container.

In a container the kernel hides a lock whose process has ended, though another process still keeps it. Where the container also forbids kcmp(2), as Docker's do, processes that share an open file cannot be told from those that have one each.

## Columns

- **`COMMAND`**, **`PID`**\
  The process that has the lock. The one that took it can have ended, as after `flock 9` in a shell. Then it is the first process that still has the file open. The kernel names nobody for an OFDLCK, so this goes for one too. Of several that look alike, each belongs to another open file, where the original gives all of them to the first process.

- **`TYPE`**\
  FLOCK for flock(2), POSIX for fcntl(2), OFDLCK for a lock of an open file, and LEASE.

- **`SIZE`**, **`INODE`**, **`MAJ:MIN`**, **`PATH`**\
  The size of the file, which is empty for an empty file, its inode number, its device, and its name.

- **`MODE`**\
  READ or WRITE. A star after it means that the process still waits for the lock.

- **`M`**\
  1 for a mandatory lock, which Linux has no longer.

- **`START`**, **`END`**\
  The first and the last byte that are locked. An END of 0 is the end of the file.

- **`BLOCKER`**\
  The process that a waiting one waits for.

- **`HOLDERS`**\
  Every process that keeps the lock, because it has the locked file open, as PID,COMMAND,FD. The kernel does not tell apart several OFDLCK that look alike, so each of them names the processes of all.

## Where it works

The locks come from `/proc/locks`, which Linux and Breenix have. Breenix does not list a lock that still waits, nor tell who has a locked file open, so BLOCKER and HOLDERS are empty there. macOS and FreeBSD do not have it, so lslocks fails there, but for `-H`.

## Related

[flock(1)](flock.md), [fuser(1)](fuser.md), [lsof(8)](lsof.md), proc\_locks(5)

[Manual page](../../userland/man/pages/man8/lslocks.8) · [All commands](README.md)
