<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/blkid.1. Do not edit it by hand. -->

# blkid

Identify file systems on block devices and in image files.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [47 test cases](../../userland/blkid/suite).

> [!NOTE]
> **What's missing:** Some types, such as BitLocker, VMFS, and the arrays of those RAID controllers that have a format of their own, which it does not recognize. [Limits](#limits) has more.

## Usage

```
blkid [OPTIONS] [DEVICE...]
blkid -L LABEL | -U UUID
blkid -p [OPTIONS] DEVICE...
blkid -i DEVICE...
```

Print the type, label, UUID, and other tags of the file system, swap area, or partition table on each DEVICE, which is a block device or an image file. Without a DEVICE, every block device that has one is shown, RAM disks left out. A partition also gets the PARTUUID and PARTLABEL that its disk's table gives it. Reading a device needs permission to open it, so other users see nothing.

## Options

- **`-L`**, **`--label LABEL`**\
  Print the name of the device that has this label

- **`-U`**, **`--uuid UUID`**\
  Print the name of the device that has this UUID

- **`-t`**, **`--match-token NAME=VALUE`**\
  Show only devices with this tag

- **`-l`**, **`--list-one`**\
  With `-t`, stop after one device. With `-o` device the reference then looks at every device and not at the operands, which are what this one looks at.

- **`-s`**, **`--match-tag TAG`**\
  Select a tag, repeat to select several

- **`-o`**, **`--output FORMAT`**\
  Choose full, value, export, udev, json, list, or device

- **`-d`**, **`--no-encoding`**\
  Keep the bytes of labels as they are

- **`-i`**, **`--info`**\
  Show the I/O limits of a device

- **`-k`**, **`--list-filesystems`**\
  List the types that can be identified

- **`-c`**, **`--cache-file FILE`**\
  Accepted, and without effect: there is no cache

- **`-g`**, **`--garbage-collect`**\
  Accepted, and without effect: there is no cache

- **`-p`**, **`--probe`**\
  Show every detail of each DEVICE. The first one without a result ends the command. `-t`, `-l`, and `-o` list are for the other mode. A disk that is there but cannot be read ends this with status 2, as it does with `-i`

- **`-D`**, **`--no-part-details`**\
  With `-p`, leave out the partition's table entry

- **`-n`**, **`--match-types LIST`**\
  Accept only these types, or none of them when the list starts with no

- **`-u`**, **`--usages LIST`**\
  Accept only filesystem, raid, crypto, or other, or none of them after no

- **`-O`**, **`--offset BYTES`**\
  With `-p`, start probing here

- **`-S`**, **`--size BYTES`**\
  With `-p`, probe this much

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

## What counts as a result

A header whose checksum is wrong does not count, and neither do two that contradict each other, such as those of two file systems on one device. The header of `ddf_raid_member` or drbd at the end of a device does not count either when a file system or swap area has that place now. The data in an encrypted volume, or in a member of an array or of a volume group, can look like anything, so only the container is shown. The first two versions of MINIX have no more than a number of two bytes, which a count, a UUID, or data can be by chance. It does not count where another type has a whole header or its data, not even in [wipefs(1)](wipefs.md). wipefs lists every other signature, those of damaged headers included.

## Exit status

0 when something was found, 2 when nothing was or when `-p` ended early, 4 for a usage error of low-level probing, and 1 for other errors.

## Limits

These are identified: vfat, exfat, ntfs, ext2, ext3, ext4, their journal devices (jbd), xfs, its logs on devices of their own (`xfs_external_log`), btrfs, f2fs, erofs, squashfs, squashfs3, cramfs, romfs, ubi, ubifs, iso9660, udf, hfs, hfsplus, apfs, ufs, `zfs_member`, jfs, reiserfs, nilfs2, minix, bfs, gfs2, ocfs2, ReFS, breenfs, swap areas, bcache, bcachefs, drbd, vdo, `crypto_LUKS`, `DM_verity_hash`, `linux_raid_member`, `ddf_raid_member` (the arrays of RAID controllers that keep to the format of SNIA), `LVM2_member`, and the partition tables gpt, dos, and mac.

Other types are not. Those are BitLocker, VMFS, `VMFS_volume_member`, the arrays of RAID controllers that have a format of their own (Intel, NVIDIA, Silicon Image, Promise, LSI MegaRAID, HighPoint, Adaptec, JMicron, and VIA), `DM_integrity`, `DM_snapshot_cow`, `LVM1_member`, stratis, `ceph_bluestore`, and older or rarer ones, such as reiser4, zonefs, befs, hpfs, vxfs, gfs, and ocfs. Of drbd only version 9 is known. Of the checksums of btrfs only CRC-32C is verified. What a partition says of itself, such as its name, is shown for the tables gpt and dos.

A label is whatever somebody wrote on the disk, so three formats of `-o` are stricter than those of the reference. export also puts a backslash before each of ; & | ( and ), which the reference leaves as they are, so a line is one word to a shell. In udev, characters that a shell acts on, controls, and malformed bytes are an underscore in `ID_FS_LABEL` and the like, the `_ENC` form has the exact text, and in every other value they are \\x and two digits. The reference prints the SUBSYSTEM of a `crypto_LUKS` header as it is, so a newline in one adds a property of its own. list shows controls and malformed bytes as \\x and two digits.

`-H` (`--hint`) is missing. Every run reads the devices, because results are never cached. On macOS and FreeBSD only image files are read. A disk device, and a list of all devices, are refused.

## Related

[findfs(1)](findfs.md), [lsblk(1)](lsblk.md), [wipefs(1)](wipefs.md)

[Manual page](../../userland/man/pages/man1/blkid.1) · [All commands](README.md)
