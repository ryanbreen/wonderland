<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/losetup.8. Do not edit it by hand. -->

# losetup

Set up and control loop devices.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [28 test cases](../../userland/losetup/suite).

## Examples

Make an image, use it as a disk with partitions, and let it go. The second command prints the name of the device.

```sh
truncate -s 64M disk.img
losetup -P -f --show disk.img
losetup -d /dev/loop0
```

## Usage

```
losetup [options] [LOOPDEV]
losetup [options] -f | LOOPDEV FILE
```

A loop device shows a file as a block device, so the file can hold a file system or a partition table. losetup sets devices up, detaches them, and lists them. LOOPDEV can be written loop0 for `/dev/loop0`. A name with a slash in it, such as ./loop0, is a path as it stands.

With no option, and with `-a` or `-l`, losetup prints a table of the devices in use. With LOOPDEV alone it prints one line about that device.

A change needs permission to open the device, which root usually has.

## Options

- **`-a`**, **`--all`**\
  List every device in use, a line for each. With `-l` or `-J`, print the table.

- **`-d`**, **`--detach LOOPDEV...`**\
  Detach these devices. One that is still mounted or open is detached at its last close.

- **`-D`**, **`--detach-all`**\
  Detach every device in use.

- **`-f`**, **`--find`**\
  Print the first unused device. With FILE, set that device up. For a user who may not open `/dev/loop-control`, it is one that exists already. The original names `/dev/loop0` to that user even if the system has no such device.

- **`-c`**, **`--set-capacity LOOPDEV`**\
  Read the size of the file again, after it has changed.

- **`-j`**, **`--associated FILE`**\
  List the devices that show FILE. With `-o`, only those that start at that offset.

- **`-L`**, **`--nooverlap`**\
  Refuse a file whose data another device already shows. With `-f`, use the device that shows exactly this data. That device must be read-only if `-r` is given, and it must not be without `-r`.

- **`-o`**, **`--offset NUM`**\
  Start NUM bytes into the file. NUM can have a suffix, such as K, M, G, KiB, or KB.

- **`--sizelimit NUM`**\
  Show at most NUM bytes of the file.

- **`-b`**, **`--sector-size NUM`**\
  Set the logical sector size, a power of two from 512 up to the page size.

- **`-P`**, **`--partscan`**\
  Have the kernel look for partitions.

- **`-r`**, **`--read-only`**\
  Refuse writes to the device.

- **`--direct-io[=on|off]`**\
  Read and write the file without the page cache.

- **`--loop-ref STRING`**\
  Set the reference string that the REF column shows.

- **`--show`**\
  Print the name of the device after `-f` FILE sets it up.

- **`-v`**, **`--verbose`**\
  Accepted for compatibility.

- **`-J`**, **`--json`**\
  Print the table as JSON, also with `-a`, `-j`, or LOOPDEV.

- **`-l`**, **`--list`**\
  Print the table.

- **`-n`**, **`--noheadings`**\
  Leave out the table's headings.

- **`-O`**, **`--output COLUMNS`**\
  Print these columns. +COLUMNS adds columns to the usual ones. `--help` lists them all.

- **`--output-all`**\
  Print every column.

- **`--raw`**\
  Print the values without alignment.

- **`-h`**, **`--help`**\
  Show a summary of the options and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Notes

A part of the file past its last whole sector is out of reach, and losetup warns about a file too small or a size that is not a multiple of 512.

A kernel without loop devices has no device to open, so losetup reports "No such file or directory".

## Exit status

0 on success, and 1 on an error.

## Related

[mount(8)](mount.md), [partx(8)](partx.md), [lsblk(8)](lsblk.md), [truncate(1)](truncate.md), loop(4)

[Manual page](../../userland/man/pages/man8/losetup.8) · [All commands](README.md)
