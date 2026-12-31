<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/partprobe.1. Do not edit it by hand. -->

# partprobe

Refresh partition information.

Compared with **GNU Parted 3.6**, the version in Debian 13, in 8 of its [9 test cases](../../userland/partprobe/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
partprobe [-ds] [DEVICE ...]
```

Tell the kernel to refresh partition tables. Image files are read only. It reads DOS tables, GPTs with up to 131072 entries, and those of the kinds sun, dvh (SGI), bsd, mac, amiga, and atari, in the sectors of the disk. The summary lists the partitions in the order of the disk, and puts the numbers of the logical ones in angle brackets after the extended one that holds them. A DOS table whose partitions overlap is refused. Without operands, enumerate devices from `/proc/partitions`, limited to 1 MiB and 4096 entries. Only root may refresh a table. While a partition of the disk is in use, the others are refreshed one by one, and the one in use can only get another size. If the kernel keeps one that has changed otherwise, partprobe names it and ends with status 1. A table of any kind that does not hold together, because a checksum or a mark is wrong or the boot records of the logical partitions do not lead to their end, is an error that names the kind, and the kernel keeps what it has. A disk with a table that partprobe does not read, such as one of AIX, is refused while it is in use, and stays as it was. When it is not, the kernel reads its table. A disk that ends before its GPT does is refused, and the kernel keeps what it has.

## Options

- **`-s`**, **`--summary`**\
  Print the table type and partition numbers. A disk without a table shows as msdos without partitions, and one with a file system in its place as loop with the partition 1. A table of a PC-98 counts in the cylinders of the drive, and is shown only together with `--dry-run`. One of the kind aix is an error that names the kind, with status 1

- **`-d`**, **`--dry-run`**\
  Leave the kernel table unchanged

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

## Where it works

Linux and Breenix refresh a table. Breenix does not say which entries are partitions, so name the disk there. The kernel of Breenix reads only DOS tables and GPTs itself. On macOS and FreeBSD only the table of an image file is read and summarized. A disk device, and a run without operands, are refused.

[Manual page](../../userland/man/pages/man1/partprobe.1) · [All commands](README.md)
