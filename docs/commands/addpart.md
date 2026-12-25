<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/addpart.8. Do not edit it by hand. -->

# addpart

Tell the kernel about a new partition.

Compared with **util-linux 2.41.6** in all of its [8 test cases](../../userland/addpart/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
addpart DISK NUMBER START LENGTH
```

Tell the kernel that DISK has partition NUMBER, beginning START sectors in and LENGTH sectors long, in 512-byte sectors. The disk itself is not read or written; use [partx(8)](partx.md) to add what its table says.

## Options

- **`-h`**, **`--help`**\
  Show a summary of usage and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, 1 on failure.

## Where it works

Linux and Breenix serve BLKPG on a whole disk with root; Breenix refuses an overlapping partition as busy. macOS and FreeBSD have no BLKPG.

## Related

[delpart(8)](delpart.md), [resizepart(8)](resizepart.md), [partx(8)](partx.md)

[Manual page](../../userland/man/pages/man8/addpart.8) · [All commands](README.md)
