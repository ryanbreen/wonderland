<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/wipefs.1. Do not edit it by hand. -->

# wipefs

List or erase the signatures on a device.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [29 test cases](../../userland/wipefs/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
wipefs [OPTIONS] DEVICE...
```

List the file system, swap, and partition table signatures on each DEVICE, which is a block device or an image file. With `-a` or `-o`, erase them. Erasure changes only the identifying bytes, so the backup that `-b` makes can undo it. A device or an image file that is mounted, used for swapping, or claimed by another program is refused before anything is written, unless `-f` is given. An image file is in use while a loop device over it is, whatever its name is by then. The reference does not look at the loop devices, and erases such a file. After a partition table is erased from a disk, the kernel reads the disk again, once every DEVICE is done, so that `wipefs -a /dev/sdb /dev/sdb1` finds the partition. It does so when another DEVICE failed, or when a message could not be written, too, where the reference leaves the kernel with the old partitions. If the kernel could not be asked to read a disk again, because its name is gone for example, wipefs says so, also with `-q`, and ends with status 1.

A control character or a malformed byte in a label is shown as \\x and two digits, and with `-p` a space and a backslash are too, so a label cannot steer the terminal or add a line.

## Options

- **`-a`**, **`--all`**\
  Erase every signature

- **`-o`**, **`--offset N`**\
  Erase the signature at this decimal or hexadecimal offset, repeat for several

- **`-t`**, **`--types LIST`**\
  Consider only these types, or all others when the list starts with no

- **`-b`**, **`--backup[=DIR]`**\
  Keep the erased bytes in DIR/wipefs-NAME-OFFSET.bak, in the home folder by default. It needs `-a` or `-o`. With `-n` no file is made, where the original makes it

- **`-f`**, **`--force`**\
  Erase a device that is in use, and a partition table that is not on a whole disk

- **`--lock[=MODE]`**\
  Take an exclusive flock(2) on each DEVICE before erasing, so that udev and others that take it wait. MODE is yes or 1, the default, which waits for whoever has it, nonblock, which ends then, or no or 0. Without `--lock`, the variable `LOCK_BLOCK_DEVICE` can hold the mode. A lock that can't be taken ends wipefs with status 1, where the original erases nothing either and ends with 0

- **`-n`**, **`--no-act`**\
  Show the operation without writing

- **`-q`**, **`--quiet`**\
  Omit erasure reports

- **`-i`**, **`--noheadings`**\
  Omit column names

- **`-J`**, **`--json`**\
  Show the list as JSON. With `-p` too, the list is that of `-p`

- **`-O`**, **`--output LIST`**\
  Choose from UUID, LABEL, LENGTH, TYPE, OFFSET, USAGE, and DEVICE, for a list and not with `-a` or `-o`

- **`-p`**, **`--parsable`**\
  Print lines of offset, UUID, label, and type, separated by commas

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

## Limits

Only the types that [blkid(1)](blkid.md) names are found. Partition tables in an image file or on a partition need `--force`. A header of a GUID partition table is listed and erased even if its checksums are wrong or it describes a larger disk. The reference leaves such a header where it is and does not mention it. A backup file is readable by its owner alone. Where the loop device cannot be opened, for want of rights or of its file in `/dev`, an image file counts as in use only while it has the name that it was attached by.

## Related

[blkid(1)](blkid.md)

[Manual page](../../userland/man/pages/man1/wipefs.1) · [All commands](README.md)
