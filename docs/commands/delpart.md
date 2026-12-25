<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/delpart.8. Do not edit it by hand. -->

# delpart

Tell the kernel to forget a partition.

Compared with **util-linux 2.41.6** in all of its [6 test cases](../../userland/delpart/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
delpart DISK NUMBER
```

Tell the kernel to remove partition NUMBER of DISK from its list. The disk is not written, so the partition table keeps the partition. The kernel refuses a partition that is mounted or otherwise in use.

## Options

- **`-h`**, **`--help`**\
  Show a summary of usage and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, 1 on failure.

## Where it works

Linux and Breenix serve BLKPG on a whole disk with root. macOS and FreeBSD have no BLKPG.

## Related

[addpart(8)](addpart.md), [resizepart(8)](resizepart.md), [partx(8)](partx.md)

[Manual page](../../userland/man/pages/man8/delpart.8) · [All commands](README.md)
