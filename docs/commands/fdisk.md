<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fdisk.1. Do not edit it by hand. -->

# fdisk

Show or edit the partition table of a disk.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [40 test cases](../../userland/fdisk/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

List the partitions of a disk.

```sh
fdisk -l /dev/sda
```

## Usage

```
fdisk [OPTIONS] DISK
fdisk -l [OPTIONS] [DISK...]
fdisk -s DISK...
```

Edit the partition table of DISK, a block device or an image file, by commands of one letter. The changes stay in memory: w writes them and leaves, and q leaves without writing. A disk without a table starts with a new, empty DOS one. The tables are DOS, GPT, Sun, SGI (IRIX), and BSD, also a BSD label in a partition of a DOS disk.

`Ctrl-C` and `Ctrl-D` end a question, and the command that asked it changes nothing. This is so as well when n asks whether to remove a signature, where the original keeps the new partition. At the prompt for a command they leave the editor, which asks first if there are changes that were not written: an answer that starts with n goes back to them. When the editor is on a terminal and nobody reads its output any more, it ends with an error, writes nothing, and leaves the terminal as it was. The original leaves it changed. When the caller of fdisk ignores SIGPIPE, the editor goes on without its output: it still takes commands, w still writes the table, and the exit status is the usual one. The original goes on too, and reports a write error with status 1 at the end.

After a write to a device, the kernel reads the new table. If a partition of the disk is in use, fdisk warns at the start, and the kernel gets the other partitions one by one. The one in use can get another size, so a mounted partition can grow; if it moved or is gone, the kernel keeps the old one until the system starts again, and fdisk says so. If the kernel can't read the table for another reason, the exit status is 1.

A disk may hold a file system or something else of its own beside its table, and so may the place of a new partition. fdisk names what it finds, and `--wipe` and `--wipe-partitions` say what a write does with it.

## Options

- **`-b`**, **`--sector-size SIZE`**\
  Take sectors of 512, 1024, 2048, or 4096 bytes, whatever the disk says. This is for the image of a disk with larger sectors, as a file does not tell them

- **`-B`**, **`--protect-boot`**\
  Keep the boot code in the first sector when a new table is written. Without this it is cleared, as in the original

- **`--bytes`**\
  Show sizes in bytes

- **`-c`**, **`--compatibility[=nondos]`**\
  Accepted; the DOS mode is refused

- **`-L`**, **`--color[=always|auto|never]`**\
  Show headings in bold and warnings in red: always, never, or with auto, the default, when standard output is a terminal, `NO_COLOR` is not set, and TERM is not dumb

- **`-l`**, **`--list`**\
  Show the partitions of each DISK, or of every disk that has a device

- **`--lock[=yes|no|nonblock]`**\
  Take an exclusive flock(2) on DISK while it is edited, so that udev and others that take it wait. yes, the default, also written as 1, waits for whoever has it; nonblock ends then with status 1; and no is also written as 0. Without `--lock`, the variable `LOCK_BLOCK_DEVICE` can hold the mode. `--list` and `--getsz` take no lock

- **`-n`**, **`--noauto-pt`**\
  Do not begin with a new DOS table on a disk that has no table. The editor then has none until g, G, o, s, or I makes one

- **`-o`**, **`--output LIST`**\
  Show these columns, separated by commas; +LIST adds to the usual ones

- **`-s`**, **`--getsz`**\
  Show the size of each DISK in units of 1024 bytes

- **`-t`**, **`--type dos|gpt|sun|sgi|bsd`**\
  Recognize only this kind of table. The editor refuses a disk with another kind

- **`-u`**, **`--units[=sectors|cylinders]`**\
  List positions in sectors, the default, or in cylinders of 255 heads and 63 sectors

- **`-w`**, **`--wipe always|never|auto`**\
  Erase the signatures of file systems, RAID members, and swap areas that the disk itself holds, when the table is written. auto, the default, does so for a user at a terminal. What lies in one of the disk's partitions is not the disk's own and stays, such as the superblock of a RAID member in the last partition, which the reference takes for one of the disk and erases. A signature in the first 440 bytes, as of a FAT volume, goes only with a new table that clears the boot code. Except with never, a new table also removes an old one of another kind

- **`-W`**, **`--wipe-partitions always|never|auto`**\
  Erase the signatures in a new partition, when the table is written. auto, the default, asks a user at a terminal, and otherwise leaves them. An extended partition and the last logical one in it can end with the same signature. The last answer about it counts, where the reference erases it after one yes

- **`-x`**, **`--list-details`**\
  Like `-l`, with more columns

- **`-h`**, **`--help`**\
  Show a guide

- **`-V`**, **`--version`**\
  Show the version

The columns of a GPT are Device, Start, End, Sectors, Size, Type, Type-UUID, Attrs, Name, and UUID. Those of a DOS table are Device, Boot, Start, End, Sectors, Cylinders, Size, Id, Type, Start-C/H/S, End-C/H/S, and Attrs. A Sun table has Flags, and an SGI one Attrs, in place of Boot. Those of a BSD label are Slice, Start, End, Sectors, Cylinders, Size, Type, Fsize, Bsize, and Cpg.

## Commands

- **`a`**\
  Turn the bootable flag of a partition on or off (DOS), or the read-only one (Sun), or choose the partition to start from (SGI)

- **`b`**\
  Edit the BSD label in a partition of a DOS disk, or make one there. r goes back to the DOS table. On an SGI disk, b sets the name of the file that the computer starts

- **`c`**\
  Turn the flag on or off that a partition can be mounted (Sun), or choose the one for swap space (SGI)

- **`d`**\
  Delete a partition

- **`e`**\
  Resize a partition. The size is in bytes, or ends in K, M, G, T, or P, or in S for sectors. The data in the partition is not moved, and what lies past a smaller size is no longer in it. In a BSD label, e edits what it says of the drive

- **`F`**\
  Show the free areas

- **`g`**, **`G`**, **`o`**, **`s`**\
  Start a new GPT, SGI, DOS, or Sun table. An SGI disk gets its volume header as partition 9 and all of the disk as partition 11, and a Sun disk gets one partition for the system, one for swap space, and all of the disk as partition 3. In a BSD label, s shows all that it says

- **`i`**\
  Show everything about a partition

- **`I`**, **`O`**\
  Load the table from a script of [sfdisk(8)](sfdisk.md), or save it as one

- **`l`**\
  List the partition types and their aliases, on a terminal with the pager of PAGER, or with less. An L at the question of t does the same

- **`m`**\
  Show the menu

- **`n`**\
  Add a partition. The last sector may be a number, +SECTORS or `-SECTORS`, or +SIZE or `-SIZE` with K, M, G, T, or P; a size ends at the closest multiple of 1 MiB. In the last sector and in the size for e, a number is octal after 0, hexadecimal after 0x, and binary after 0b

- **`p`**\
  Show the table

- **`t`**\
  Change the type of a partition: a hexadecimal code in a DOS table, a number from the list or a UUID in a GPT, or an alias

- **`v`**\
  Check the table

- **`x`**\
  Open the expert menu, which r leaves. In the BSD label of a DOS disk, x puts another partition of the disk into the label

The expert menu has i for the disk identifier, f to number the partitions in disk order, and p, which shows more columns. d shows the bytes of the first sector, and D those of the table, as the disk has them now. For a DOS table it also has b, which moves the start of a partition and leaves its end and the data where they are, and F, which writes the cylinders, heads, and sectors of each partition again if they are not those of its place. For a GPT it has n for the name of a partition, u for its UUID, l for the number of entries in the table, and A, B, R, and S for its attributes. For Sun and SGI tables it has c, h, and s for the cylinders, heads, and sectors of a track, the last two of which can change only while there is no partition. For a Sun table it also has a, e, i, o, and y for the alternate cylinders, extra sectors, interleave, rotation speed, and physical cylinders.

## Limits

A DOS table has four primary partitions, of which one may be extended, with at most 60 logical ones in it. Each of these needs a free sector before it for its boot record. An extended partition can't move, lose its type, or end before its last logical partition, and there is no second one: the reference allows all of this, and loses the logical partitions. When a boot record is damaged, the commands a, d, e, n, t, and w, and f and i of the expert menu, are refused, and the disk stays as it was. The commands g, o, and I replace the whole table, and w then writes the new one. A new GPT has 128 entries; one that is there can have up to 131072, and their number stays. When one of its copies is damaged, the other one is used, and w writes both. When its protective DOS table is damaged so that it looks like another one, the same commands are refused as for a damaged boot record, where the reference makes the changes. The same is so for a disk that ends before its GPT does, such as a copy that was cut short. When a partition reaches past the end of the disk, w is refused until it is deleted or made smaller; the reference writes such a table. l refuses a table that would lose a partition, where the reference drops it. Hybrid tables are not supported, and neither are the old ways of positions in cylinders (u, c, `--cylinders`, `--heads`, and `--sectors`). T, which discards sectors, is missing: [blkdiscard(8)](blkdiscard.md) does that for a partition, and [sfdisk(8)](sfdisk.md) for the free areas.

A Sun table has 8 partitions, an SGI one 16, and a BSD label up to 16, by letters. A partition of a Sun table starts on a cylinder, and another start is asked for again. No partition starts by default where the label is, or the code to start from that belongs to it. A start that is typed there is refused, but for those that the system of the table has there itself, such as partition a of a BSD label at 0, and fdisk then says what lies there. A Sun or SGI label with a wrong checksum is no label. A size is exact in all of them: +10M makes a partition of 10 MiB, where the reference makes some a sector larger. A new SGI partition starts behind the volume header. A Sun disk with more cylinders than its label can count gets more sectors for each track. A type, a flag, or a name that such a table can't have is refused. In an SGI volume header, the file sgilabel is not written, and in a BSD label, i shows a partition and does not install the code that starts the system, which needs the files of a BSD system. A BSD label in a partition of a DOS disk counts from the start of the disk or from that of the partition. Its partition c says which: fdisk shows and changes the label in the way that it has. When c doesn't tell, as after the partition was made smaller near the start of the disk, types and the data of the drive can be changed, and no partition can be made, deleted, or moved.

A type that is not known leaves the partition as it was, where the reference may set type 0, which stands for no partition. A UUID that another partition has is refused. A control character in the name of a partition shows as \\x and two hexadecimal digits for each byte, also in i, where the reference prints it as it is. An old partition table inside a new partition is not named and stays, as in the reference. `--list` without a DISK leaves out RAM disks. The free areas that F shows inside an extended partition end before the boot record of the next logical partition, where the reference counts it, and one more sector, as free. The check of v also reports a primary partition that overlaps an extended one without logical partitions, which the reference passes. A line of input may have 4096 bytes.

## Where it works

On FreeBSD and macOS the disks cannot be listed, so `-l` needs the name of an image file. The kernel of Breenix reads only DOS tables and GPTs, so there the partitions of the others are no devices.

## Related

[blkid(8)](blkid.md), [cfdisk(1)](cfdisk.md), [lsblk(1)](lsblk.md), [partx(8)](partx.md), [sfdisk(1)](sfdisk.md), [wipefs(8)](wipefs.md)

[Manual page](../../userland/man/pages/man1/fdisk.1) · [All commands](README.md)
