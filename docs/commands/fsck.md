<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fsck.1. Do not edit it by hand. -->

# fsck

Check file systems, each with the program for its type.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [17 test cases](../../userland/fsck/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Options for the checker](#options-for-the-checker) · [Exit status](#exit-status) · [Environment](#environment) · [Limits](#limits) · [Related](#related)

## Examples

Check a file system, and repair what is wrong without questions.

```sh
fsck -fy /dev/sdb1
```

Check all that `/etc/fstab` lists, with safe repairs only.

```sh
fsck -A -T -p
```

Show what would run for the volume at a mount point.

```sh
fsck -N /home
```

Check one by its mount point, and show the progress.

```sh
fsck -C /home
```

Give an option to the checker of the type, here `-n` to change nothing.

```sh
fsck -t ext4 backup.img -- -n
```

## Usage

```
fsck [-A] [-t TYPES] [-C [FD]] [-r [FD]] [-lMNPRsTV] [CHECKER_OPTIONS]
     [VOLUME...] [-- CHECKER_WORDS]
```

Run fsck.TYPE for each volume, or without one for each in the filesystem table, one after the other. A volume is named by its device, by an image file, by `LABEL=NAME`, `UUID=ID`, or the like, or by the directory where the table mounts it. When a label or a UUID leads to no device, nothing is checked.

fsck reads the volume to find its type. When it tells none, the table says it, and else `-t` with one type. When nothing tells the type of a full path, and nothing at all is recognized there, the checker of ext2 looks at it. A partition table, a boot sector, or the signature of another type is enough to keep that checker away, also when a checksum is wrong or the rest is damaged: fsck then says what it found, changes nothing, and ends with status 8. A table that `FSTAB_FILE` names does not choose the checker of a device that is named here.

Volumes on different disks are checked at the same time. Those on the same disk, image files, and devices made of others, such as RAID, wait for each other.

Any fsck.TYPE on PATH is used. That for MINIX is built in.

## Options

- **`-A`**\
  Walk the filesystem table in pass order: first the root, then the volumes of each pass together, as far as they are on different disks. Skip missing images marked nofail, and entries whose type has no checker here. An entry of type auto is read to find its type. A missing table lists nothing. The table is `/etc/fstab`, or the file `FSTAB_FILE` names.

- **`-t TYPES`**\
  Select comma-separated types, or with no or ! before each of them all others. The word `opts=OPTION` selects by an option in the table, `noopts=OPTION` by its absence, and loop is the same as `opts=loop`.

- **`-C [FD]`**\
  Have the checkers of ext2, ext3, and ext4 show their progress as a bar, or write it to this descriptor. One of them does so at a time, and the next follows when it ends.

- **`-r [FD]`**\
  When a checker ends, print its status, the most memory that it had in KiB, and the seconds that it took by the clock, in the program, and in the kernel. With a descriptor, write there the same without the words.

- **`-l`**\
  Hold the lock `/run/fsck/DISK.lock` during the check, and wait for it first, so that other runs with `-l` do not slow this one down. That is for one volume, and only for a disk that turns: for others there is no lock.

- **`-M`**\
  Pass over what is mounted

- **`-N`**, **`-V`**\
  Preview the invocation or show it while running

- **`-T`**, **`-R`**\
  Omit the heading or skip the root entry with `-A`

- **`-P`**\
  With `-A`, check the root beside the others of its pass, not first and alone

- **`-s`**\
  Check one volume at a time. Checkers that ask need that, or they ask at the same time.

- **`-h`**, **`--help`**\
  Show this guide

- **`--version`**\
  Show the version

## Options for the checker

Every other option goes to the checker as it is, such as `-a`, `-f`, `-n`, `-p`, `-v`, and `-y`. A word after one of any other letter goes along as its value, unless it has a slash. After `--` every word goes to the checker, so that the images come before it. The checker of MINIX takes `-a`, `-f`, `-n`, `-p`, and `-y`, and refuses `-n` with a letter that repairs.

## Exit status

The statuses of all checkers together, each bit on its own:

- **`0`**\
  Nothing was wrong

- **`1`**\
  Errors were repaired

- **`2`**\
  A checker says that the system should be restarted

- **`4`**\
  Errors are left

- **`8`**\
  An image could not be checked, or has no checker

- **`16`**\
  The command line is wrong

- **`32`**\
  The user ended a check

SIGINT and SIGTERM end all checkers that run, and no other one is started.

## Environment

- **`FSTAB_FILE`**\
  A table to use in place of `/etc/fstab`

- **`FSCK_MAX_INST`**\
  How many checkers may run at the same time

- **`FSCK_FORCE_ALL_PARALLEL`**\
  When it is there, check all volumes of a pass at the same time, whatever disks they are on

## Limits

MINIX images use 1 KiB blocks and zones, at most 1 GiB and 65535 inodes. Block devices and image files are accepted, and one that is mounted or in use is not changed. Structural damage can require manual recovery. A mount table of more than 256 MiB is refused.

A name that does not begin with a slash is a volume here, and a word for the checker in the original. When nothing tells the type of such a file, that is an error, and `-t` names the type. A type without a checker is an error with status 8, where the original passes over the volume with status 0. For a disk with partitions, for a file system that it does not know, and for one whose header is damaged, the original starts the checker of ext2, which with `-y` can put an older ext4 back over it. This one does so too when no signature is left at all, when it does not know the type, and when `-t` or the table names one of ext2, ext3, and ext4 for a volume that does not tell its own. The original also checks two volumes on one disk at the same time when both are named on the command line, and counts them in what `-N` shows, where each has the number 1 here. The disks are known where there is a `/sys`, and elsewhere volumes wait for each other.

## Related

[e2fsck(1)](e2fsck.md), [fsck.minix(1)](fsck.minix.md), [fsck.fat(8)](fsck.fat.md), [mkfs(1)](mkfs.md)

[Manual page](../../userland/man/pages/man1/fsck.1) · [All commands](README.md)
