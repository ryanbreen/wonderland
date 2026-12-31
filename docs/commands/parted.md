<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/parted.8. Do not edit it by hand. -->

# parted

Partition a disk or an image file.

Compared with **GNU Parted 3.6**, the version in Debian 13, in 129 of its [154 test cases](../../userland/parted/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [Numbers](#numbers) · [Flags](#flags) · [Safety](#safety) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

```sh
parted -s /dev/sdb mklabel gpt mkpart data ext4 1MiB 100%
mkfs.ext4 /dev/sdb1
```

Give a new disk one partition, and make a file system in it.

```sh
parted /dev/sdb print free
```

Show the partitions and what is free.

```sh
parted -s -f /dev/sdb print resizepart 1 100%
resize2fs /dev/sdb1
```

Use the new space of a disk that was made larger.

```sh
parted -s -- disk.img mkpart logs 1MiB -1GiB unit s print
```

In an image file, make a partition that leaves 1 GiB free, and show it in sectors.

## Usage

```
parted [-fjms] [-a KIND] [DISK [COMMAND [WORDS]]...]
parted -l
```

Show the partition table of DISK, a block device or an image file, and change it. The table is a GPT, an msdos (DOS) one, or that of a computer that is no PC: an Amiga, an Atari, a BSD system, a Mac, a PC-98, an SGI (dvh), or a Sun. Several commands can follow each other on one command line. Without a command, parted asks for them, and a terminal has a history and completes names with Tab. Without DISK, it takes the first disk that it finds.

Each command writes its change at once. There is no undo, and quit saves nothing. A command that ends with an error, or is answered with No or Cancel, has written nothing. parted asks before it does something that loses data, and with `-s` that is an error.

A command that fails ends the command line, and so it does in a pipe or a file with commands: nothing after it runs, and the exit status is 1. At a terminal, parted asks for the next command. When select fails, no disk is chosen.

A file system is not a part of its partition. Make one with [mkfs(1)](mkfs.md) after mkpart, and make it larger after resizepart, or smaller before it, for example with [resize2fs(8)](resize2fs.md).

Commands, units, flags, and other names can be cut short, as long as they fit only one. In a word, quotes keep blanks together. The shell takes one pair of quotes away, so a name with a blank needs two: 'name 1 "My data"'.

## Options

- **`-a`**, **`--align KIND`**\
  How to align new partitions: to what the disk is fastest with (optimal, the default), to the least that it needs (minimal), to cylinders (cylinder), or not at all (none). For a disk that does not tell, and for an image file, optimal is a multiple of 1 MiB. Numbers that name one sector are taken as they are

- **`-f`**, **`--fix`**\
  With `-s`, answer Fix where a GPT does not use all of the disk

- **`-j`**, **`--json`**\
  Show tables as JSON

- **`-l`**, **`--list`**\
  Show the tables of all disks

- **`-m`**, **`--machine`**\
  Show tables for a program: a line for the unit, one for the disk, and one for each partition, with colons between the fields and a semicolon at the end. With `-m` and `-j`, standard output has only the tables, and prompts and everything else go to standard error

- **`-s`**, **`--script`**\
  Never ask. A question that a user would have to answer ends parted with status 1, but mklabel replaces an old table. Without a terminal, a question gets the answer by which no data is lost

- **`-h`**, **`--help`**\
  Show this guide

- **`-v`**, **`--version`**\
  Show the version

## Commands

- **`align-check min|opt N`**\
  Tell whether partition N is aligned. With `-s`, the exit status is the answer, and nothing is printed

- **`help [COMMAND]`**\
  List the commands, or explain one

- **`mklabel KIND`**, **`mktable KIND`**\
  Write a new, empty table of the kind gpt, msdos, amiga, atari, bsd, dvh, mac, pc98, or sun. All partitions of the old one are gone then. The kind loop is a disk without a table, all of which is one partition

- **`mkpart NAME [FS] START END`**\
  On a gpt, amiga, mac, or pc98 disk, make a partition with this name. '""' is an empty one

- **`mkpart primary|extended|logical [FS] START END`**\
  On an msdos, atari, or dvh disk, make a partition of this kind. FS, such as ext4, fat32, ntfs, or linux-swap, only chooses the type of the partition. "help mkpart" lists them all. The extended partition of a dvh disk is its volume header, and the logical ones are the files in it

- **`mkpart [FS] START END`**\
  On a bsd or sun disk, make a partition

- **`name N NAME`**\
  Name partition N of a gpt, amiga, mac, or pc98 disk, or a file in the volume header of a dvh disk

- **`print [devices|free|list|all|N]`**\
  Show the table. free also shows the free areas, devices lists the disks, list and all show the tables of all disks, and a number asks whether there is such a partition

- **`quit`**\
  Leave

- **`rescue START END`**\
  Look for a file system that starts in this range and is in no partition, and offer to make a partition for it. Only a user at a terminal can take the offer. With `-s` or without an answer, nothing is written, and the status is 1

- **`resizepart N END`**\
  Move the end of partition N. Its data and its file system stay as they are

- **`rm N`**\
  Delete partition N

- **`select DISK`**\
  Work on another disk

- **`set N FLAG on|off`**, **`toggle N FLAG`**\
  Set, clear, or turn over a flag of partition N

- **`disk_set FLAG on|off`**, **`disk_toggle FLAG`**\
  The same for a flag of the disk. A gpt disk has `pmbr_boot`, which marks the entry of its protective DOS table for firmware that wants to see one marked

- **`type N ID`**\
  Set the type of partition N: a UUID on a gpt disk, and a number such as 0x83 on an msdos disk

- **`unit UNIT`**\
  Show and read numbers in this unit

- **`version`**\
  Show the version

## Numbers

START and END are places on the disk. A number with a minus counts from its end, so `-1s` is the last sector. Put `--` before DISK then, or the minus looks like an option.

The units are s for sectors, B for bytes, kB, MB, GB, and TB for powers of 1000, KiB, MiB, GiB, and TiB for powers of 1024, % of the disk, cyl for cylinders, and chs for a cylinder, a head, and a sector with commas between them. compact, the default, shows each number in a unit that suits it, and takes numbers without a unit as MB.

A number in sectors, in bytes, or in a unit of 1024 is exact, and an END in a unit of 1024 is the sector before it, so that 1MiB to 2MiB and 2MiB to 3MiB do not overlap. Every other number stands for all places that would be shown alike: 1GB is anywhere from half of a gigabyte to one and a half. In this range parted takes the aligned place that is closest, or the end of the free area. When the partition can't be where the numbers say, parted names the closest place that it can have and asks. With `-s` that is an error.

## Flags

A flag stands for the type of a partition or for a bit in its entry. "help set" lists them.

- **`gpt`**\
  boot and esp (EFI system partition), swap, hidden, raid, lvm, hp-service, prep, msftres, `bios_grub`, atvrecv, diag, `legacy_boot`, msftdata, irst, `chromeos_kernel`, `bls_boot`, linux-home, and `no_automount`

- **`msdos`**\
  boot, swap, hidden, raid, lvm, lba, palo, prep, msftres, diag, irst, esp, and `bls_boot`

- **`amiga`**\
  boot, hidden, raid, and lvm

- **`atari`**\
  boot

- **`dvh`**\
  boot, for a file in the volume header, and root and swap, for a partition

- **`mac`**\
  boot, root, swap, raid, and lvm. root and swap give the partition its type and this name

- **`pc98`**\
  boot and hidden

- **`sun`**\
  boot, root, raid, and lvm

A bsd label has no place for flags, so setting one changes nothing, and parted says so.

## Safety

The second copy of a GPT is written first, and the first one once the disk has it, so that a disk always has a whole table, the old or the new one, also when the power fails. The other kinds have an order for that too. When both tables have to be read from the same sectors, as with a new mac table on a disk with a pc98 one, mklabel takes the old one away first. When the disk refuses a write, parted puts back what was there, but for a sector that another program has written since. The kernel gets the new partitions afterward. If it can't take one because it is in use, parted says so.

Before it writes, parted reads the table again. When another program has changed it since you saw it, nothing is written, parted shows the new table, and the command is an error. For the time of the write, parted claims a disk and locks an image file, and waits up to 5 seconds for another program that has it. An image file that stays locked is an error.

A partition that is in use is not deleted, moved, or made shorter without a question, and with `-s` not at all. The same holds for one that would get another number, as the logical partitions after a deleted one do. While a partition of the disk is in use, mklabel is refused in the same way.

When one copy of a GPT is damaged, parted says so and uses the other, and the next change writes both. When both are, or a boot record of a logical partition is, or a table of another kind does not hold together, nothing but mklabel changes the disk. Each entry of a mac table has the number of all entries, and that of the first one counts. When another entry has a different one, as after a power failure, the next change puts it right. When the disk has grown, or its table ends early, parted offers to use all of the disk (Fix) or to go on with the table as it is (Ignore). `-s` goes on, and `-s` `-f` repairs it. Then resizepart can use the new space. parted warns when the copies of a GPT differ, and when the boot records of logical partitions lead in a circle.

A disk with a table of the kind aix is shown as unknown, and so is one with a GPT that its MBR does not show. mklabel asks before it replaces a table of any kind, a file system, or anything else at the places where tables are, but not with `-s`. It clears only what the old table had for itself, and nothing in its partitions. For a table inside of a partition it always asks, and with `-s` that is an error.

## Exit status

0, or 1 after an error.

## Limits

A table of the kind aix is named, and not shown, made, or changed. A disk that is one file system has the kind loop, with one partition, which is shown and can't be made or changed. A FAT volume whose first sector also holds a DOS table is shown as that table.

A new msdos table gets code that a PC with a BIOS starts from, as does one that has none when it changes. The code is Wonderland's own. It loads the first sector of the partition with the flag boot and starts it, or says why it can't. Other code stays, and that of an old table is replaced by mklabel. A new gpt has none.

Partitions of sun, amiga, and pc98 disks are whole cylinders. One of a bsd disk starts behind the first 8 KiB, which are for the label and the code to start from. One of a sun disk can start with the disk, as its file systems spare the label, and parted warns of it. The number of an amiga partition is its place in the list, so those behind a deleted one move up. The extended partition of an atari disk has the number 0, and can be deleted and made again, but not changed. The map partition of a mac disk stays. On a dvh disk, rm of the volume header deletes the files in it. Where a pc98 partition is depends on the heads and sectors of the drive, so an image file has to have the ones that it was made with. A disk has 255 heads and 63 sectors here, a loop device 255 and 2, or more for larger sectors, and an image file 4 and 32, unless the msdos table says otherwise. With `-a` cylinder, rough numbers can put a partition up to a cylinder beside where other programs have it. The flag `cylinder_alignment` is shown then and can't be changed.

When a neighbor goes, the boot record of a logical partition stays where it is. The type of an extended partition with logical ones can't be changed. An entry of type 0 is shown as a partition, and the first sector of an msdos disk is not shown as free.

After mkpart, print shows the file system that you named, although the partition has none until [mkfs(1)](mkfs.md) makes it. The next run of parted shows what is there. Control characters in a name or a label are shown as \\x and two digits, and in JSON as \\u and four.

rescue finds the file systems that [blkid(1)](blkid.md) knows, as far as they tell their size, and only where one starts in the range. A FAT12 volume is shown as fat12.

The name of a gpt partition has at most 36 units of UTF-16. A longer one is cut, with a warning. After a write error, the answers are Retry and Cancel.

## Where it works

On Breenix a disk opens only for reading while one of its partitions is mounted, so unmount them before a change. Its kernel reads only msdos and gpt tables, so the partitions of the others are no devices there. On FreeBSD and macOS parted works on image files, and on no devices.

## Related

[blkid(1)](blkid.md), [fdisk(1)](fdisk.md), [lsblk(1)](lsblk.md), [mkfs(1)](mkfs.md), [partprobe(1)](partprobe.md), [resize2fs(8)](resize2fs.md), [sfdisk(1)](sfdisk.md)

[Manual page](../../userland/man/pages/man8/parted.8) · [All commands](README.md)
