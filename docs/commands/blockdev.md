<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/blockdev.1. Do not edit it by hand. -->

# blockdev

Ask the kernel about block devices, and change their settings.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [11 test cases](../../userland/blockdev/suite).

[Where it works](#where-it-works) says how the systems differ.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Make a device read-only.

```sh
blockdev --setro /dev/loop0
```

Let it be written again.

```sh
blockdev --setrw /dev/loop0
```

Show the sector size and the length of a disk, with a label for each.

```sh
blockdev -v --getss --getsz /dev/sda
```

## Usage

```
blockdev [-v|-q] COMMAND ... DEVICE ...
blockdev --report [DEVICE...]
```

Do the commands in order for each device, and print one line for each value. The first command that fails, and a device that cannot be opened, end the run. An unknown command, or a number that is not one, is found before the first command runs, so that it leaves the device alone; the original does the commands before it. A device is opened for reading. A change needs the rights of root, and lasts until the system stops or the device goes away, except that of `--setbsz`.

## Options

- **`-v`**\
  From here on, say what each value is, and whether each change succeeded.

- **`-q`**\
  From here on, print only the values, as at first.

- **`--report`**\
  Show the read-only flag, the read-ahead, the sector, the block, the first sector of a partition, and the size of the devices given, or of all in `/proc/partitions`. It has to come first, and all that follows is devices. A value that the kernel does not tell is a dash. For the first sector that is so without sysfs, where the original would show a 0.

- **`-h`**, **`--help`**\
  Show a summary.

- **`-V`**, **`--version`**\
  Show the version.

## Commands

- **`--setro`**, **`--setrw`**\
  Make the device read-only, or writable again. Programs that have it open for writing already can still write.

- **`--getro`**\
  Print 1 for a device that is read-only, and 0 for another.

- **`--getsz`**, **`--getsize64`**\
  Print the size in units of 512 bytes, or in bytes. The first works for a plain file too.

- **`--getsize`**\
  Print the size in units of 512 bytes by an older request. Use `--getsz` instead.

- **`--getss`**, **`--getpbsz`**\
  Print the bytes in a logical sector, or in a physical one.

- **`--getbsz`**, **`--setbsz BYTES`**\
  Print or set the bytes in a block of the kernel's cache. The kernel forgets a new number when the device is closed, so `--setbsz` only counts for the commands after it.

- **`--getra`**, **`--setra SECTORS`**, **`--getfra`**, **`--setfra SECTORS`**\
  Print or set how many units of 512 bytes are read ahead, for the device or for a file system on it. Linux keeps one number for both.

- **`--getiomin`**, **`--getioopt`**\
  Print the bytes in the smallest request that costs nothing extra, or in the best one. The second is 0 when the device names none.

- **`--getalignoff`**\
  Print by how many bytes the start of the device misses a physical sector.

- **`--getmaxsect`**\
  Print how many units of 512 bytes one request can hold.

- **`--getdiscardzeroes`**\
  Print 1 if discarded blocks read as zeros. Linux always answers 0.

- **`--getdiskseq`**\
  Print a number that no other disk had since the system started.

- **`--getzonesz`**\
  Print the units of 512 bytes in a zone, or 0 for a device without zones.

- **`--flushbufs`**\
  Write out what is cached for the device, and drop it.

- **`--rereadpt`**\
  Read the partition table again. This fails while a partition is in use.

A number is decimal, from `-2147483648` to 2147483647. The kernel refuses or rounds what it cannot use.

## Exit status

0 when all went well, and 1 otherwise.

## Where it works

Linux answers every request. Breenix answers all but `--getsize`, `--getfra`, `--setra`, `--setfra`, `--setbsz`, `--getdiscardzeroes`, `--getdiskseq`, and `--getzonesz`, which fail there. On macOS and FreeBSD only `--getsz` of a plain file works. A request that the system does not know fails with "Inappropriate ioctl for device".

## Related

[losetup(8)](losetup.md), [lsblk(8)](lsblk.md), [sfdisk(8)](sfdisk.md)

[Manual page](../../userland/man/pages/man1/blockdev.1) · [All commands](README.md)
