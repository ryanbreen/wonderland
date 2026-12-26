<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/partx.8. Do not edit it by hand. -->

# partx

List a partition table, or tell the kernel about its partitions.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [48 test cases](../../userland/partx/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Bugs](#bugs) for what is missing or different.

## Usage

```
partx [-a|-d|-l|-P|-r|-s|-u] [OPTION] ... [--nr RANGE | PARTITION] DISK
partx [-a|-d|-l|-P|-r|-s|-u] [OPTION] ... PARTITION
```

Read the MBR or GPT partition table on DISK and list it, or change the kernel's list of DISK's partitions to agree with it. partx never writes the disk. A PARTITION operand alone names its disk; given with DISK, it selects that partition, as `--nr` does. PARTITION must be a partition of DISK, judged by the names with links resolved and, where the kernel lists both devices in `/proc/partitions`, by the kernel's names for their device numbers. A node that is another disk's partition under a misleading name (a bind mount, say) is refused with "partition and disk name do not match", where util-linux's partx accepts it. With PARTITION, `-a`, `-d`, and `-u` act only once `/proc/partitions` lists both devices, and refuse when it cannot be read.

A control character or a malformed byte in the name of a partition is shown as \\x and two digits, so that a name cannot steer the terminal.

## Options

- **`-a`**, **`--add`**\
  Add the table's partitions to the kernel's list. For an image file, partx attaches a loop device first and adds them there; losetup `-j` names it, and losetup `-d` detaches it. If the range is wrong or the partitions cannot be added, partx detaches it again, where util-linux's partx leaves it. A range without any partition, or a table that has none, attaches nothing and is not an error; util-linux's partx leaves a loop device then too.

- **`-d`**, **`--delete`**\
  Remove partitions from the kernel's list. With `--nr`, one that is not there is not an error. Without it, a disk that has no partitions in the kernel's list is one, as with util-linux's partx, so a second `-d` ends with status 1. A reversed `--nr` range is refused.

- **`-u`**, **`--update`**\
  Bring the kernel's list in line with the table.

- **`-s`**, **`--show`**\
  Print a table of the partitions (the default).

- **`-r`**, **`--raw`**\
  Print it without padding.

- **`-P`**, **`--pairs`**\
  Print it as `KEY="value"` pairs.

- **`-l`**, **`--list`**\
  Print one line per partition in the older form.

- **`-o`**, **`--output LIST`**\
  The columns to print, separated by commas: NR, START, END, SECTORS, SIZE, NAME, UUID, TYPE, FLAGS, and SCHEME. +LIST adds to the usual ones.

- **`--output-all`**\
  Print every column.

- **`-b`**, **`--bytes`**\
  Print SIZE in bytes.

- **`-g`**, **`--noheadings`**\
  Leave out the heading line.

- **`-n`**, **`--nr RANGE`**\
  Only partitions M, M:, `:N`, or M:N; negative numbers count from the last.

- **`-t`**, **`--type TYPE`**\
  Read only a table of this type, dos or gpt.

- **`-S`**, **`--sector-size SIZE`**\
  Read the table with this sector size.

- **`--list-types`**\
  Print the table types partx reads, dos and gpt, and exit. util-linux's partx lists thirteen.

- **`-v`**, **`--verbose`**\
  Describe each step.

## Bugs

GPT is read only with 512-byte sectors. On a disk with 4096-byte logical sectors, or with `-S` 4096, listing, `-a`, and `-u` refuse a GPT table as "failed to read partition table" and change nothing. `-d` does not read the table, so it works on such a disk. DOS tables are read at any sector size. A disk that ends before its GPT does is refused in the same way, where util-linux's partx finds no partitions on it and says nothing.

## Exit status

0 on success, 1 on failure.

## Where it works

Listing works on every host. Adding, removing, and updating use BLKPG, which Linux and Breenix serve on a whole disk with root. macOS and FreeBSD have no BLKPG, and a kernel without loop devices adds nothing for an image file.

## Related

[addpart(8)](addpart.md), [delpart(8)](delpart.md), [resizepart(8)](resizepart.md), [partprobe(1)](partprobe.md)

[Manual page](../../userland/man/pages/man8/partx.8) · [All commands](README.md)
