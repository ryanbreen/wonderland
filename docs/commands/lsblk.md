<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsblk.1. Do not edit it by hand. -->

# lsblk

List block devices.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 99 of its [106 test cases](../../userland/lsblk/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Filters](#filters) · [Columns](#columns) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

List the disks and their partitions, with file systems and labels.

```sh
lsblk -f
```

## Usage

```
lsblk [OPTIONS] [DEVICE...]
```

List disks with their partitions and the devices built on them as a tree, or only each DEVICE. RAM disks are left out, unless they are named or `-a` is given, and so are loop devices without a file, unless `-a` is given.

Facts about a device come from `/proc/partitions`, sysfs, and the mount table. Its file system comes from udev's database in `/run/udev`, and when that has nothing from the device itself, which needs permission to read it: other users then see those columns empty. `--properties-by` changes that.

On a terminal that is narrower than the table, the longest columns give way: text such as a model is cut, and a long name or mount point runs over, with the rest of its row on the next line.

## Options

- **`-A`**, **`--noempty`**\
  Leave out devices without a size

- **`-a`**, **`--all`**\
  Show RAM disks and unused loop devices too

- **`-b`**, **`--bytes`**\
  Show sizes in bytes

- **`--ct NAME[:COLUMN[:FUNCTION]]`**\
  Print a line NAME below the table, with the number of devices that it shows. FUNCTION is count, or min, max, or sum for the least, the greatest, or the total of the numbers in COLUMN. Sizes count in bytes. The option can be given many times

- **`--ct-filter EXPRESSION`**\
  Count only the devices that match in each `--ct` that follows, up to the next `--ct-filter`

- **`-D`**, **`--discard`**\
  Show discard capabilities

- **`-d`**, **`--nodeps`**\
  Leave out partitions and dependent devices

- **`-E`**, **`--dedup COLUMN`**\
  Show only the first device with each value of COLUMN, and what is built on it. Devices without a value are always shown, and so are partitions that have the value of their disk

- **`-e`**, **`--exclude LIST`**\
  Leave out the devices with these major numbers, instead of RAM disks. A partition follows its disk, whatever its own number is. A device built on others, such as a mapped device, counts by its own number. In the original it depends on the order in which the kernel lists the devices whether it is left out. With `-s` the numbers are those of the devices where a tree starts

- **`-f`**, **`--fs`**\
  Show file system identity, usage, and mount points

- **`-H`**, **`--list-columns`**\
  List the columns

- **`--highlight EXPRESSION`**\
  Show the devices that match in red. This is only for a table on a terminal, and not if TERM is dumb, empty, or not set

- **`-I`**, **`--include LIST`**\
  Show only the devices with these major numbers, in the same way

- **`-i`**, **`--ascii`**\
  Draw the tree in ASCII, as is done outside UTF-8 locales

- **`-J`**, **`--json`**\
  Print JSON

- **`-l`**, **`--list`**\
  Print a flat list

- **`-M`**, **`--merge`**\
  Show a device that is built on several others once, below all of them, with lines from each. Without this option, it is shown below every one of them

- **`-m`**, **`--perms`**\
  Show owners and permissions

- **`-N`**, **`--nvme`**\
  Show NVMe disks

- **`-n`**, **`--noheadings`**\
  Hide the column labels

- **`-O`**, **`--output-all`**\
  Show every column

- **`-o`**, **`--output LIST`**\
  Select columns, or add them to the default ones after a +

- **`-P`**, **`--pairs`**\
  Print `KEY="value"` pairs

- **`-p`**, **`--paths`**\
  Show full device paths

- **`--properties-by LIST`**\
  Where to look for file systems, partition tables, and names of disks: file, udev, or blkid, separated by commas, and the first that has an answer gives it. The word none ends the list. With `--sysroot`, file is the text that stands for the device in the copy. blkid reads the device. The default is file,udev,blkid

- **`-Q`**, **`--filter EXPRESSION`**\
  Show only the devices that match, as a list, or with `-T` as trees. See [Filters](#filters)

- **`-r`**, **`--raw`**\
  Escape separators and omit alignment

- **`-S`**, **`--scsi`**\
  Show SCSI disks

- **`-s`**, **`--inverse`**\
  Show what each device is built on

- **`-T`**, **`--tree[=COLUMN]`**\
  Print a tree, drawn in this column. An unknown one is reported, and there is a list

- **`-t`**, **`--topology`**\
  Show I/O limits and schedulers

- **`-v`**, **`--virtio`**\
  Show virtio disks

- **`-w`**, **`--width N`**\
  Fit the table into N characters, on a terminal or not. 0 sets no limit

- **`-x`**, **`--sort COLUMN`**\
  Sort by a column. The output is a list unless `-T` is given

- **`-y`**, **`--shell`**\
  Use column names that a shell takes as variables

- **`-z`**, **`--zoned`**\
  Show zones

- **`--sysroot DIR`**\
  Read the files of another system, copied to DIR. A DIR that is not there is an error, where the original shows nothing

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

The options `-D`, `-f`, `-m`, `-N`, `-S`, `-t`, `-v`, and `-z` each choose columns. Together, they show those of all of them, in the order given.

## Filters

An expression compares columns with each other, with numbers, and with text in quotes. Sizes are in bytes whatever the table shows, and a number may end in K, M, G, T, P, or E. A column alone is true if it holds a number other than 0, or any text. For example:

```sh
lsblk -Q 'TYPE == "part" && SIZE > 10G'
lsblk -T -Q 'MOUNTPOINTS || NAME =~ "^nvme"'
```

A device that is built on several others has a place below each, with another PKNAME. A list shows it once, at the first place that matches, and `--ct` counts it once if any does. With `-M` it has one place, below the first of them.

- **`== != < <= > >=`**\
  Compare. The words eq, ne, lt, le, gt, and ge do the same

- **`=~ !~`**\
  Match an extended regular expression, or do not

- **`&& || !`**\
  Combine. The words and, or, and not do the same. && and || have the same rank and go from left to right, as in the reference: use parentheses

## Columns

- **`ALIGNMENT`**\
  Alignment offset

- **`ID-LINK`**\
  The shortest name that udev has given the device in `/dev/disk/by-id`

- **`ID`**\
  That name after its first hyphen

- **`DISC-ALN`**\
  Discard alignment offset

- **`DAX`**\
  Dax-capable device

- **`DISC-GRAN`**\
  Discard granularity

- **`DISK-SEQ`**\
  Disk sequence number

- **`DISC-MAX`**\
  Discard max bytes

- **`DISC-ZERO`**\
  Discard zeroes data

- **`FSAVAIL`**\
  Filesystem size available for unprivileged users

- **`FSROOTS`**\
  Mounted filesystem roots

- **`FSSIZE`**\
  Filesystem size

- **`FSTYPE`**\
  Filesystem type

- **`FSUSED`**\
  Filesystem size used

- **`FSUSE%`**\
  Filesystem use percentage, of all blocks and to the nearest one. The one that [df(1)](df.md) shows leaves out the blocks that only the superuser can fill.

- **`FSVER`**\
  Filesystem version

- **`GROUP`**\
  Group name

- **`HCTL`**\
  Host:Channel:Target:Lun for SCSI

- **`HOTPLUG`**\
  Whether the device, or what it is attached to, can be taken away

- **`KNAME`**\
  Internal kernel device name

- **`LABEL`**\
  Filesystem LABEL

- **`LOG-SEC`**\
  Logical sector size

- **`MAJ:MIN`**\
  Major:minor device number

- **`MAJ`**\
  Major device number

- **`MIN`**\
  Minor device number

- **`MIN-IO`**\
  Minimum I/O size

- **`MODE`**\
  Device node permissions

- **`MODEL`**\
  Device identifier

- **`MQ`**\
  Device queues

- **`NAME`**\
  Device name

- **`OPT-IO`**\
  Optimal I/O size

- **`OWNER`**\
  User name

- **`PARTFLAGS`**\
  Partition flags

- **`PARTLABEL`**\
  Partition LABEL

- **`PARTN`**\
  Partition number

- **`PARTTYPE`**\
  Partition type code or UUID

- **`PARTTYPENAME`**\
  Partition type name

- **`PARTUUID`**\
  Partition UUID

- **`PATH`**\
  Path to the device node

- **`PHY-SEC`**\
  Physical sector size

- **`PKNAME`**\
  Internal parent kernel device name

- **`PTTYPE`**\
  Partition table type

- **`PTUUID`**\
  Partition table identifier

- **`RA`**\
  Read-ahead of the device

- **`RAND`**\
  Adds randomness

- **`REV`**\
  Device revision

- **`RM`**\
  Removable device

- **`RO`**\
  Read-only device. When sysfs does not say, the device itself is asked, which takes the right to read it, and without that right it counts as writable.

- **`ROTA`**\
  Rotational device

- **`RQ-SIZE`**\
  Request queue size

- **`SCHED`**\
  I/O scheduler name

- **`SERIAL`**\
  Disk serial number

- **`SIZE`**\
  Size of the device

- **`START`**\
  Partition start offset (in 512-byte sectors)

- **`STATE`**\
  State of the device

- **`SUBSYSTEMS`**\
  De-duplicated chain of subsystems

- **`MOUNTPOINT`**\
  Where the device is mounted

- **`MOUNTPOINTS`**\
  All locations where the device is mounted

- **`TRAN`**\
  Device transport type

- **`TYPE`**\
  Device type

- **`UUID`**\
  Filesystem UUID

- **`VENDOR`**\
  Device vendor

- **`WSAME`**\
  Write same max bytes

- **`WWN`**\
  Unique storage identifier

- **`ZONED`**\
  Zone model

- **`ZONE-SZ`**\
  Zone size

- **`ZONE-WGRAN`**\
  Zone write granularity

- **`ZONE-APP`**\
  Zone append max bytes

- **`ZONE-NR`**\
  Number of zones

- **`ZONE-OMAX`**\
  Maximum number of open zones

- **`ZONE-AMAX`**\
  Maximum number of active zones

## Exit status

0 on success, 1 for an error, 32 when none of the named devices was found, and 64 when only some were.

## Limits

The debugging variables `LSBLK_DEBUG`, `LIBBLKID_DEBUG`, `LIBMOUNT_DEBUG`, and `LIBSMARTCOLS_DEBUG` do nothing. Only the file systems that [blkid(1)](blkid.md) lists are recognized without udev. The table of partitions is limited to 1 MiB and 4096 devices, and the output to 65536 rows: a stack of mirrors on mirrors doubles them with each layer, and `--merge` does not.

Some things differ from the reference on purpose. Here `-E` shows the first device with each value; there, the choice follows no plain rule, and with SIZE or TYPE none may be left. For a device with several places, a list and `--ct` look at all of them for one that matches the filter; there, only at the one that a directory happens to give first. `-M` shows every device; there, some are missing when one is built on another and on what that is built on. Rows with equal values keep the order of the devices in `-x`. With `--sysroot`, the swap areas are those of the copy, and `-s` works for partitions too. A file system is found in a container without udev's database.

## Where it works

On Breenix, ROTA is there only for a disk that says whether it turns, and SERIAL, for root, only for one that has a number. DISC-MAX is empty there.

lsblk reads proc(5) and sysfs(5), which macOS does not have. It is not supported there, except with `--sysroot`: it says so and exits with status 1.

The same holds for FreeBSD, whose geom(8) and gpart(8) show the disks.

## Related

[blkid(1)](blkid.md), [findmnt(1)](findmnt.md)

[Manual page](../../userland/man/pages/man1/lsblk.1) · [All commands](README.md)
