<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/resizepart.8. Do not edit it by hand. -->

# resizepart

Tell the kernel a partition's new length.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [7 test cases](../../userland/resizepart/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Bugs:** GPT is read only with 512-byte sectors, so on a disk with 4096-byte logical sectors a GPT partition is not found and nothing is changed. A disk that ends before its GPT does, such as a copy that was cut short, is refused with that reason.

## Usage

```
resizepart DISK NUMBER LENGTH
```

Tell the kernel that partition NUMBER of DISK is now LENGTH sectors long, in 512-byte sectors. Its start stays where the disk's partition table puts it, so the partition must be on DISK's table. The disk is not written: change the table first, with a partitioning tool, and then tell the kernel.

## Options

- **`-h`**, **`--help`**\
  Show a summary of usage and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, 1 on failure.

## Where it works

Linux and Breenix serve BLKPG on a whole disk with root; Breenix refuses a change that would move the start. macOS and FreeBSD have no BLKPG.

## Related

[addpart(8)](addpart.md), [delpart(8)](delpart.md), [partx(8)](partx.md)

[Manual page](../../userland/man/pages/man8/resizepart.8) · [All commands](README.md)
