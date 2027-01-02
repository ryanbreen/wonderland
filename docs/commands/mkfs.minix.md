<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mkfs.minix.1. Do not edit it by hand. -->

# mkfs.minix

Format a MINIX image.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [4 test cases](../../userland/mkfs-minix/suite).

> [!NOTE]
> **Limits:** MINIX images use 1 KiB blocks and zones, at most 1 GiB and 65535 inodes. Block devices and image files are accepted, and one that is mounted or in use is not changed. Structural damage can require manual recovery.

## Usage

```
mkfs.minix [-c] [-1|-2|-v] [-n LENGTH] [-i COUNT] IMAGE [BLOCKS]
```

Create a MINIX filesystem on a block device or in an image file in 1024-byte blocks.

## Options

- **`-c`**, **`--check`**\
  Read all selected blocks before writing

- **`-n`**, **`--namelength N`**\
  Reserve 14 or 30 bytes per name (default 30)

- **`-v`**, **`-2`**\
  Use version 2 instead of version 1. Version 3 is not made

- **`-i`**, **`--inodes N`**\
  Request N inodes

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

[Manual page](../../userland/man/pages/man1/mkfs.minix.1) · [All commands](README.md)
