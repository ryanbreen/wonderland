<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sfdisk.1. Do not edit it by hand. -->

# sfdisk

Change partition tables from scripts.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 121 of its [122 test cases](../../userland/sfdisk/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
sfdisk [OPTIONS] DISK
sfdisk COMMAND DISK [PARTITION [VALUE]]
```

Read a partition script from standard input and write the table that it describes to DISK, a block device or an image file.

Use label: with dos, gpt, sun, sgi, or bsd before the partition lines. Each line gives a start, a size, a type, and an optional \* for a bootable partition, separated by commas or blanks, or names them, as in `size=1G`, `type=L`, `name="data"`, and `uuid=UUID`. A value with a comma or a blank in it goes in quotes. An omitted start or size takes the first free area, or the largest one on a GPT disk. With a size and no start, a DOS partition takes the first free area that holds it.

A size is a number of sectors, which is used as given, or it ends in K, M, G, T, P, or E, or in KB, MB, and so on for units of 1000. It may have a fraction, as in 1.5G. A size with a unit is rounded to a multiple of 1 MiB where that leaves something. A size of + takes all that is free. A number is hexadecimal after 0x, binary after 0b, and octal after 0, so 010M is 8 MiB, and 08 is refused.

In a script with label: dos, a partition whose start lies in the extended one is a logical one, and so is each one without a start when the primary ones are used up, or when its name has a number from 5 on.

With `--partno`, a start or a size after + or `-` counts from the one that the partition has: a size of +2M makes it 2 MiB larger, and a start of `-1M` moves it 1 MiB down. A partition that would then overlap another one, leave the disk, or have no sectors stays as it was. For a new partition the sign says nothing, as in the reference.

A type is a code, a GPT type UUID, a name that `--list-types` shows, of which only the letters and digits count and not their case, or one of these letters: L for Linux, S for swap, U for an EFI system partition, H for home (GPT only), X for a Linux extended partition, E for an extended partition (DOS only), R for Linux RAID, and V for LVM. Sun and SGI tables have L, S, R, and V, and a BSD label has S.

The output of `--dump` is a script. In a name, \\x and two hexadecimal digits stand for a byte. A list and a dump show each control character in this way, so that the name of a partition cannot change the terminal. So do `--part-label` and the messages, where the reference prints it as it is.

Lines before the first partition can also say what the table is like: label-id: gives its identifier, and for a GPT, first-lba: and last-lba: give the first and the last sector for partitions, and table-length: the number of entries, 128 if it is not there. pmbr-boot: yes marks the protective entry in front of a GPT as the one to boot from.

A dump of a Sun, SGI, or BSD label has these lines too where a new label would be another one, so that a restore makes the same label again: geometry: with its cylinders, heads, and sectors of a track, as in 1023/16/63, label-offset: 64 for a BSD label in the first sector of the disk, whole-disk: none for one without partition c, and label-bytes: with each other field that differs, as its place in the label and its bytes in hexadecimal. The files in the volume header of an SGI disk, and the code that starts a system, are in no script. When there are such files, sfdisk names them on standard error.

In a script with label: sun or label: sgi, attrs= gives the flags of a partition. On a Sun disk they are u for one that is not mounted and r for one that is read-only. On an SGI disk they are boot for the partition to start from and swap for the one with swap space. By custom, partition 3 of a Sun disk is all of the disk, with the type 5. On an SGI disk that is partition 11, with the type 6, and partition 9 is the volume header, with the type 0. A script that marks no partition of an SGI disk with boot or swap makes a table without these marks.

A line that says nothing ends the script: sfdisk shows what the table would have become, and the disk stays as it was. A user at a terminal can go on with another line.

These words, each on a line of its own, are commands:

- **`print`**\
  Show the partitions

- **`write`**\
  Write the table and end

- **`quit`**\
  End as the end of the input does. When standard input is a terminal, sfdisk shows the table and asks whether to write it. Otherwise nobody can answer, and the table is written, as the reference does: use abort to give up

- **`abort`**\
  End with status 1, and leave the disk as it was

- **`help`**\
  Show a short guide

Once every partition of the table is in use, sfdisk writes it and reads no further, as the reference does. An abort after the line that fills the table comes too late: to try a script, use `--no-act`.

A script without a partition line and without label: makes no new table. The one on the disk stays, and a disk without one is left alone with status 1.

Before a script changes a disk, sfdisk checks that nobody is using it or its partitions, and refuses otherwise. The commands that change one field of a table do not look, but `--delete` refuses to delete a partition that is in use, which the reference does. Afterward sfdisk has the kernel read the new table.

A disk may hold a file system or something else of its own beside its table, and so may the place of a new partition. sfdisk names what it finds, and `--wipe` and `--wipe-partitions` say what becomes of it.

## Options

- **`-a`**, **`--append`**\
  Keep the partitions that are there and add those of the script. The table keeps its label and its identifier, whatever `--label` and the script's headers say. A disk without a table is refused

- **`-b`**, **`--backup`**\
  Before a change, copy the sectors of the table to files, which only their owner can read. Each part of the table, such as the DOS table, the boot record of a logical partition, also of one that is gone, or a header of a GPT, gets a file `~/sfdisk-DISK-OFFSET.bak`, and one that is there already is replaced. OFFSET is where the part starts, in bytes, as in 0x00000200. This puts it back: `dd if=FILE of=DISK bs=1 seek=$((OFFSET)) conv=notrunc`. If a file can't be written, the disk stays as it was. On a disk that has grown, the second copy of a GPT is taken from where it is, where the reference copies the new end of the disk. What `--wipe` removes is not copied

- **`-O`**, **`--backup-file PATH`**\
  The same, with files PATH-DISK-OFFSET.bak

- **`--bytes`**\
  Show sizes in bytes with `--list` and `--list-free`

- **`--color[=always|auto|never]`**\
  Show headings in bold and warnings in red: always, never, or with auto, the default, when standard output is a terminal, `NO_COLOR` is not set, and TERM is not dumb

- **`-f`**, **`--force`**\
  Write to a disk that is in use, and delete partitions that are

- **`--lock[=yes|no|nonblock]`**\
  Before a change, take an exclusive flock(2) on the disk, so that udev and others that take it wait. yes, the default, also written as 1, waits for whoever has it; nonblock ends then with status 1; and no is also written as 0. Without `--lock`, the variable `LOCK_BLOCK_DEVICE` can hold the mode

- **`--move-data[=LOG]`**\
  With `--partno`, carry what the partition holds to its new start, before the table is written. The places may overlap. Each step is noted in the file LOG-PARTITION.move, or in `~/sfdisk-PARTITION.move` for `@default`. This moves the first partition up by 100 MiB: `echo +100M, | sfdisk --move-data -N 1 /dev/sdb`. Once it has begun, nothing but the disk ends the move: signals wait, and a message that can't be written is an error only at the end. If the power fails or sfdisk is killed where the places overlap, the data is lost, so make a copy first. A log that can't be begun stops the command before anything changes. One that fails later ends there, which sfdisk reports once the data and the table are in place, with status 1. When the disk fails, sfdisk puts back what has moved, waits until the disk has it, says so, and leaves the table as it was

- **`--move-use-fsync`**\
  With `--move-data`, wait after each step until the disk has what it wrote, which takes longer. Without it, that is so before a step goes over what an earlier one has read

- **`-N`**, **`--partno N`**\
  Change this partition alone, keeping the fields that the script omits. A size of + extends it to the next partition or to the end of the disk. A start or a size with a sign changes the old one by so much: ", +1G" makes the partition 1 GiB larger, and `"-1M,"` moves its start back by 1 MiB. The data stays where it is without `--move-data`. `-N` wins over `--append`, and a disk without a table is refused

- **`-n`**, **`--no-act`**\
  Do everything except write

- **`--no-reread`**\
  Do not check whether the disk is in use

- **`--no-tell-kernel`**\
  Do not have the kernel read the new table

- **`-o`**, **`--output LIST`**\
  Show these columns with `--list`, separated by commas; +LIST adds to the usual ones. [fdisk(1)](fdisk.md) names them

- **`-q`**, **`--quiet`**\
  Omit progress messages, and with `--list` and `--list-free` the lines on the disk

- **`--sector-size SIZE`**\
  Take sectors of 512, 1024, 2048, or 4096 bytes, whatever the disk says. This is for the image of a disk with larger sectors, as a file does not tell them: `sfdisk --sector-size 4096 -d disk.img`. A script counts in the sectors that its sector-size line names, and is converted for a disk with others. Its grain counts in bytes, and is rounded down to sectors of the disk, but to no less than one

- **`-w`**, **`--wipe always|never|auto`**\
  Erase the signatures of file systems, RAID members, and swap areas that the disk itself holds. auto, the default, does so for a user at a terminal. What lies in one of the disk's partitions is not the disk's own and stays, such as the superblock of a RAID member in the last partition, which the reference takes for one of the disk and erases. A signature in the first 440 bytes, as of a FAT volume, goes only with a new table that clears the boot code. A script for a new table gives up the old partitions, and so removes that as well. Except with never, a new DOS table also removes the headers of an old GPT. With always, a new table clears the boot code in the first sector, which is kept otherwise

- **`-W`**, **`--wipe-partitions always|never|auto`**\
  Erase the signatures in a partition that the script makes. auto, the default, asks a user at a terminal, and otherwise leaves them. A partition that `--partno` changes keeps what it holds, and an old partition table inside a new partition is not named and stays, as in the reference

- **`-X`**, **`--label TYPE`**\
  Create a dos, gpt, sun, sgi, or bsd table when the script names none

- **`-L`**, **`--Linux`**\
  Say that this option is deprecated, and do nothing else

- **`-u`**, **`--unit S`**\
  Count in sectors, as sfdisk always does. Another unit is refused

- **`-h`**, **`--help`**\
  Show this guide

- **`-v`**, **`--version`**\
  Show the version

## Commands

- **`-A`**, **`--activate DISK [N...]`**\
  List the bootable partitions, or make these the bootable ones. A `-` clears all. On a GPT disk, this is about the entries of the protective DOS table, which some firmware wants to see marked before it starts the disk. Only an entry that is in use can be marked, where the reference marks an empty one too

- **`--delete DISK [N...]`**\
  Delete these partitions, or all. Every N is a number that the disk has now, in any order. The reference counts again after each logical partition, so that 5 6 deletes 5 and 7. One that is not there, or given twice, is an error, and nothing is written. Nobody can mount a partition that goes. When another partition of the disk is in use, the kernel drops those that go right before the table is written, and gets them back when that fails. If it does not drop one, nothing is written

- **`-d`**, **`--dump DISK`**\
  Print a reusable script

- **`--discard-free DISK`**\
  Tell the disk that no one needs the areas between its partitions, as a solid-state disk likes to know. What they held is gone. The boot records of logical partitions are left out, also one that holds only a link to the next. A disk whose table may not tell all of what is there is refused, see [Limits](#limits). With `--no-act`, the areas are listed and nothing is discarded, where the reference discards them all the same

- **`-F`**, **`--list-free [DISK...]`**\
  Show the unpartitioned areas, of every disk by default

- **`-g`**, **`--show-geometry [DISK...]`**\
  Show cylinders, heads, and sectors, of every disk by default

- **`-J`**, **`--json DISK`**\
  Describe the table in JSON

- **`-l`**, **`--list [DISK...]`**\
  Display partitions, of every disk that has a device by default

- **`-s`**, **`--show-size [DISK...]`**\
  Show sizes in units of 1024 bytes, by default of every disk and of all together

- **`-T`**, **`--list-types`**\
  List the partition types of a DOS table, or of another one with `-X`

- **`-V`**, **`--verify [DISK...]`**\
  Check the table, of every disk by default. A disk without one is no error

- **`--disk-id DISK [ID]`**\
  Print or change the disk identifier

- **`--part-attrs DISK N [LIST]`**\
  Print or change the attributes of a GPT partition, or the flags of one in a Sun or SGI table

- **`--part-label DISK N [NAME]`**\
  Print or change the name of a GPT partition

- **`--part-type DISK N [TYPE]`**\
  Print or change a partition type

- **`--part-uuid DISK N [UUID]`**\
  Print or change the UUID of a GPT partition

- **`-r`**, **`--reorder DISK`**\
  Number the partitions in the order of their starts, on a GPT without gaps. The boot records of logical partitions that change their places in the chain go to other sectors before their partitions, if there are any, so that no moment of the write leaves one of them out

- **`--relocate gpt-bak-std DISK`**\
  Write the second copy of a GPT at the end of the disk, as after the disk has grown

- **`--relocate gpt-bak-mini DISK`**\
  Write the second copy of a GPT right behind the last partition, for an image that is to be cut off there. The old copy at the end of the disk is erased; the reference leaves it. A table without a partition is refused, where the reference damages it. The next change of the table puts the copy at the end again

- **`--backup-pt-sectors DISK`**\
  Copy the sectors of the table to files, and change nothing. `--backup` says how

## Limits

A DOS table has four primary partitions, of which one may be extended, with at most 60 logical ones in it. A logical partition needs one free sector before it for its boot record; the reference refuses some starts that are closer than 1 MiB to another partition. A second extended partition is refused, and so is a change that moves the extended partition, takes its type away, or leaves a logical one outside: the reference does all of this, and loses the logical partitions. When a boot record is damaged, the table can only be shown, dumped, and replaced by a new one.

A GPT can have up to 131072 entries of 128 bytes each. When one of its copies is damaged, the other one is used, and the next change writes both. When its protective DOS table is damaged so that it looks like another one, the disk is shown as a DOS disk with a warning. Such a table can't be changed, not even with `--delete`; the reference changes it. A script for a new table still replaces it. The same is so for a disk that ends before its GPT does, such as a copy that was cut short.

When a partition reaches past the end of the disk, nothing else changes before it is deleted or made smaller; the reference makes such changes.

`--move-data` changes nothing, not even the table, when the partition gets smaller, also with the start that it had, when a boot record of a logical partition is where the data would go, or when the log can't be begun or is not a regular file. The same is so when the old place or any of the new one is in use, by whatever name DISK is given, also through a loop device over it, and when the system does not tell, as without `/sys`. This is looked at right before the first write, also with `--force`, `--no-act`, and `--no-reread`, and nobody can mount either place until the table is written. When another partition of the disk is in use, the kernel drops the old one before its data moves, and gets it back when that fails. If it does not drop it, nothing is changed. The reference writes the table in these cases, and leaves the data behind. It takes an extended partition too, which is refused here. Where the places overlap, each part of the data is on the disk itself before the next one goes over it, so a move by a small distance takes longer than with the reference. It shows no progress.

`--discard-free` refuses a disk that is in use as a whole, an image file behind a loop device, a disk with a signature of its own beside the table, such as a FAT file system without partitions, whose boot sector looks like a DOS table, a DOS table without partitions, and a table with errors. It also refuses a disk where the kernel knows a partition that the table has not, or does not tell which it knows, and one where an area that the table leaves free is mounted or otherwise in use. A partition that stands for the whole disk counts as used like any other, so nothing is free with it, unless its type is the one for unused space and it has no signature. It looks right before it discards, and after it has the lock. The reference takes such a FAT file system and such an empty table for free space and discards them.

A partition with data in its first sector does not become an extended one, whose boot record goes there. Delete it first.

`--list-free` counts the boot record of a logical partition as used, where the reference counts it, and one more sector, as free. `--verify` also reports a primary partition that overlaps an extended one without logical partitions, which the reference passes.

A Sun table has 8 partitions, each of which starts on a cylinder, an SGI one 16, and a BSD label up to 16. A start that is not on a cylinder of a Sun table is an error, and never rounded. No partition starts by default where the label is, or the code to start from that belongs to it: the first cylinders of a Sun disk, the volume header of an SGI one, and the first 8 KiB with a BSD label. A start that is given there is refused, but for a partition for the whole disk, the volume header, partition a of a BSD label at 0, and one of a Sun disk at 0, which these systems have there. sfdisk then says what lies there. Sizes in them are exact, and a type, a flag, or a name that such a table can't have is refused. A Sun or SGI label with a wrong checksum is no label. A Sun disk with more cylinders than its label can count gets more sectors for each track. A BSD label inside a DOS partition is shown and edited by [fdisk(1)](fdisk.md).

Scripts are limited to 64 KiB. GPT names use up to 36 units of UTF-16. A size of 0 and a type that is not known are refused before anything is written, where the reference makes a partition of one sector, or of type 0. The GPT commands refuse a DOS table.

The reference also takes a partition number after DISK, and changes the partition one above it. That is refused here: use `--partno`.

`-Y` or `--label-nested` is not supported. [fdisk(1)](fdisk.md) edits the BSD label in a partition of a DOS disk. Without a DISK, `--list`, `--list-free`, `--verify`, `--show-geometry`, and `--show-size` leave out RAM disks. When one of several disks can't be opened, the others still follow; the reference stops there with `--verify` and `--show-geometry`. Every disk has 255 heads and 63 sectors here, where the reference shows what the kernel says of a device.

## Where it works

On FreeBSD and macOS the disks cannot be listed, so `-l` needs the name of an image file. The kernel of Breenix reads only DOS tables and GPTs, so there the partitions of the others are no devices.

## Related

[fdisk(1)](fdisk.md), [lsblk(1)](lsblk.md), [partx(8)](partx.md)

[Manual page](../../userland/man/pages/man1/sfdisk.1) · [All commands](README.md)
