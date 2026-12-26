<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/partprobe.1. Do not edit it by hand. -->

# partprobe

Refresh partition information.

Compared with **GNU Parted 3.6**, the version in Debian 13, in all of its [6 test cases](../../userland/partprobe/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
partprobe [-ds] [DEVICE ...]
```

Tell the kernel to refresh partition tables. Image files are read only. The summary reads classic MBR or GPT tables with 512-byte sectors. The reader accepts an MBR with logical partitions, or a GPT with up to 131072 entries. The summary puts the numbers of the logical partitions in angle brackets after the extended one that holds them. A table whose partitions overlap is refused. Without operands, enumerate devices from `/proc/partitions`, limited to 1 MiB and 4096 entries. Only root may refresh a table. While a partition of the disk is in use, the others are refreshed one by one, and the one in use can only get another size. If the kernel keeps one that has changed otherwise, partprobe names it and ends with status 1. A disk with sectors of another size than 512 bytes has no summary, and while it is in use it is refused and stays as it was. When it is not, the kernel reads its table. So is one with another kind of table, such as a BSD disk label, while it is in use. A disk that ends before its GPT does is refused, and the kernel keeps what it has.

## Options

- **`-s`**, **`--summary`**\
  Print the table type and partition numbers. A disk without a table shows as msdos without partitions, and one with a file system in its place as loop with the partition 1. For a table of the kind bsd, mac, amiga, sun, dvh, atari, or pc98 there is an error that names the kind and status 1, where the reference lists the partitions

- **`-d`**, **`--dry-run`**\
  Leave the kernel table unchanged

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

## Where it works

Linux and Breenix refresh a table. Breenix does not say which entries are partitions, so name the disk there. On macOS and FreeBSD only the table of an image file is read and summarized. A disk device, and a run without operands, are refused.

[Manual page](../../userland/man/pages/man1/partprobe.1) · [All commands](README.md)
