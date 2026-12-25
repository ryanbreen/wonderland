<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mkfs.fat.1. Do not edit it by hand. -->

# mkfs.fat

Make a FAT file system.

Compared with **dosfstools 4.2**, the version in Debian 13, in all of its [20 test cases](../../userland/mkfs-fat/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
mkfs.fat [OPTIONS] TARGET [BLOCKS]
```

Make a FAT12, FAT16, or FAT32 file system on a block device or in an image file. What was there is lost. BLOCKS is the size in units of 1024 bytes. Without it, the file system fills TARGET.

A target that is mounted, also through a loop device, or in use is refused.

## Options

- **`-a`**\
  Do not align the tables and the data to clusters

- **`-A`**\
  Make the Atari variant, like `--variant=atari`. After that one, choose the standard variant

- **`-b SECTOR`**\
  Put the copy of the FAT32 boot sector in this reserved sector. 0 makes none

- **`-c`**\
  Look for bad blocks first, and mark their clusters

- **`-C`**\
  Create the file TARGET, which needs BLOCKS. A file that exists is refused

- **`-D NUMBER`**\
  Number of the BIOS drive

- **`-f COUNT`**\
  Number of file allocation tables, 1 through 4 (2)

- **`-F SIZE`**\
  Bits of an entry of the table: 12, 16, or 32. Without it, the size of the target decides

- **`-g HEADS/TRACK`**\
  Number of heads, and of sectors in a track

- **`-h NUMBER`**\
  Number of hidden sectors, those in front of the partition

- **`-i VOLID`**\
  Volume ID, a hexadecimal number of 32 bits. Without it, the time makes one

- **`-I`**\
  Use a whole disk although it has partitions, which are lost

- **`-l FILE`**\
  Read the numbers of bad blocks of 1024 bytes from FILE, one on each line

- **`-m FILE`**\
  Take the text that a computer shows when it starts from this volume from FILE, or from the standard input if FILE is `-`. 418 bytes fit, 390 with FAT32, and 70 fewer with a partition from `--mbr`. A longer text is cut, and a warning says so

- **`-M TYPE`**\
  Type of the medium: 0xf0, or 0xf8 through 0xff

- **`--mbr[=y|n|a]`**\
  Describe the disk as one partition that covers it, in the boot sector: y for yes, n for no, or a for what the disk needs, which is a built-in disk without partitions

- **`-n LABEL`**\
  Label of the volume, up to 11 characters

- **`--codepage=N`**\
  DOS code page of the label (850): a number for which [iconv(1)](iconv.md) lists the name CP with that number, such as 437, 852, 858, 866, and 932

- **`-r COUNT`**\
  Entries that the root directory of FAT12 or FAT16 has room for, at least. The number is rounded up to whole sectors, and to whole clusters without `-a`

- **`-R COUNT`**\
  Reserved sectors, at least. The number is rounded up to whole clusters without `-a`

- **`-s COUNT`**\
  Sectors in a cluster: a power of two, 1 through 128

- **`-S SIZE`**\
  Bytes in a logical sector: a power of two, 512 through 32768

- **`-v`**\
  Say what is made

- **`--variant=TYPE`**\
  Variant of the file system: standard or atari

- **`--invariant`**\
  Use a fixed volume ID and a fixed time, so that two runs make the same bytes

- **`--offset=SECTOR`**\
  Leave this many logical sectors in front of the file system

- **`--help`**\
  Show a short guide

- **`--version`**\
  Show the version

## Environment

- **`SOURCE_DATE_EPOCH`**\
  Time of the label and of the volume ID, in seconds since 1970 UTC

## Exit status

0 if the file system was made, and 1 if not.

## Limits

With the same options, a volume has the same bytes as that of the reference, except in these cases, where the reference makes a volume that is damaged, or stops:

- Cluster 2 is bad: the root directory of FAT32 begins in the first good cluster.
- A bad block is far into a volume with sectors of more than 512 bytes, or belongs to no cluster: the first is marked, and the second is no error.
- A volume that would not fit in the target is refused.
- `-c` works with `--offset`, and also reads the first and the last sector of the clusters where they are only a part of a block.
- A root directory whose entries do not fill its sectors, which `-r` and `-S` can ask for: the number is rounded up.
- More than 65535 reserved sectors or entries of the root directory after they were aligned are refused. `-a` does not align them.
- Bad clusters are not counted as free ones in FAT32.
- `-A` gives a floppy disk of 360 KiB entries of 12 bits, as the others have, and `-C` makes room for an offset in the sectors that `-A` chooses.
- `-r` is at most 32768.

In the code pages of East Asia, the second byte of a character can be that of one of the signs that no label may have, such as U+C55E in page 1361 and U+8868 in page 932. Such a label is refused, as in the reference.

The label on the command line is UTF-8 in every locale.

A volume that is mounted, or whose image file is behind a loop device in use, is refused with every option. The kernel tells of partitions through `/sys`. Where `/sys` is not mounted, a disk with partitions is formatted without `-I`, as with the reference, unless one of them is in use.

A FAT32 volume with fewer than 65525 clusters, which `-F` 32 and `-s` can make, may be unreadable on other systems. A warning says so.

## Related

[fatlabel(8)](fatlabel.md), [fsck.fat(8)](fsck.fat.md)

[Manual page](../../userland/man/pages/man1/mkfs.fat.1) · [All commands](README.md)
