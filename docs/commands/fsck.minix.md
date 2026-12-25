<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fsck.minix.1. Do not edit it by hand. -->

# fsck.minix

Check and repair a MINIX image.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [6 test cases](../../userland/fsck-minix/suite).

> [!NOTE]
> **Limits:** MINIX images use 1 KiB blocks and zones, at most 1 GiB and 65535 inodes. Block devices and image files are accepted, and one that is mounted or in use is not changed. Structural damage can require manual recovery.

## Usage

```
fsck.minix [-arf] IMAGE
```

Check a MINIX v1 or v2 file system in an image file or on a block device.

## Options

- **`-a`**, **`--auto`**\
  Apply repairs without prompting

- **`-r`**, **`--repair`**\
  Ask before each change on a terminal

- **`-f`**, **`--force`**\
  Examine a clean filesystem too

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

[Manual page](../../userland/man/pages/man1/fsck.minix.1) · [All commands](README.md)
