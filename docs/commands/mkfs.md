<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mkfs.1. Do not edit it by hand. -->

# mkfs

Make a file system, with the program for its type.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [8 test cases](../../userland/mkfs/suite).

> [!NOTE]
> **Limits:** MINIX images use 1 KiB blocks and zones, at most 1 GiB and 65535 inodes. Block devices and image files are accepted, and one that is mounted or in use is not changed. What a type can hold is in the page of its mkfs.TYPE.

## Examples

Make an ext4 file system with a label.

```sh
mkfs -t ext4 -L data /dev/sdb1
```

Show which command would make a FAT file system, and run nothing.

```sh
mkfs -VV -t vfat stick.img
```

## Usage

```
mkfs [-V] [-t TYPE] [OPTIONS] IMAGE [BLOCKS]
```

Run mkfs.TYPE with the words after the type as they are. The first word that is none of the options below, and everything after it, goes to mkfs.TYPE. The image is a block device or an existing file.

## Options

- **`-t`**, **`--type TYPE`**\
  Select mkfs.TYPE (default ext2). Any mkfs.TYPE on PATH is used. That for MINIX is built in. Wonderland has mkfs.ext2, mkfs.ext3, mkfs.ext4, mkfs.fat, mkfs.minix, mkfs.msdos, and mkfs.vfat.

- **`-V`**, **`--verbose`**\
  Show the command. Twice prints it without running it. `-V` as the only word shows the version

- **`-h`**, **`--help`**\
  Show this guide

- **`--version`**\
  Show the version

## Exit status

That of mkfs.TYPE, or 1 when there is no such program or no image is named

## Related

[mke2fs(1)](mke2fs.md), [mkfs.ext4(1)](mkfs.ext4.md), [mkfs.fat(1)](mkfs.fat.md), [mkfs.minix(1)](mkfs.minix.md), [fsck(1)](fsck.md)

[Manual page](../../userland/man/pages/man1/mkfs.1) · [All commands](README.md)
