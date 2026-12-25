<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/e2image.8. Do not edit it by hand. -->

# e2image

Save the metadata of an ext2, ext3, or ext4 volume, or clone its blocks in use.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [6 test cases](../../userland/e2image/suite).

## Usage

```
e2image [-r | -Q] [-af] [-b BLOCK] [-B BYTES] SOURCE DEST
e2image -r [-acfnp] [-b BLOCK] [-B BYTES] SOURCE DEST
```

Without `-r` or `-Q`, write a packed image to the file DEST: the superblock, the group descriptors, the tables of inodes, and the bitmaps, one after the other. debugfs and dumpe2fs read it with their option `-i`. Its header names SOURCE and the time, but not the host or the device, which the original adds.

An image tells the names, the owners, and the extended attributes of files, and with `-a` what is in them. Without `-a` it can still have all that is in small files: on a volume with the feature `inline_data` that lies in the inodes, which each kind of image copies. So look at the features with dumpe2fs `-h` before you give an image to others. A new one can be read by its owner alone.

## Options

- **`-r`**\
  Write a raw image: each block in the place where it lies on the volume, so that e2fsck, debugfs, and the rest can work on it. It has the metadata, the directories, the targets of links, and the blocks that lead to others, but not the blocks with the data of files. DEST is a file with holes, a device, or a dash for standard output, where holes are zeros. SOURCE can also be an image in the QCOW2 format, which is made a raw one again. [Notes](#notes) say when DEST cannot be a device then.

- **`-Q`**\
  Write the same blocks to the file DEST in the QCOW2 format, which virtual machines can use. Blocks of zeros are in it, as holes that take no room on the disk.

- **`-a`**\
  With `-r` or `-Q`, add the data of files, and all else that is in use, to clone the volume. The copies of the superblock and the descriptors are among it, which the original leaves out, so that the clone can still be repaired from them.

- **`-b BLOCK`**, **`-B BYTES`**\
  With `-r` or `-Q`, read the superblock at BLOCK, for a volume whose first one is damaged. It is copied as it is. `-B` gives the size of a block, which `-b` needs. Neither goes with a SOURCE in the QCOW2 format.

- **`-c`**\
  Compare each block with DEST, and write those that differ. The number of the others is shown at the end.

- **`-f`**\
  Read a volume that is mounted for writing. Without it, `-r` and `-Q` refuse one, because it changes while it is read. A packed image is made of it without a question, as by the original.

- **`-n`**\
  Write no block, and list the numbers of those that would be written. A DEST that is a file still gets the length of the volume.

- **`-p`**\
  Show on standard error how far the copy is.

## Exit status

0 when the image has all that it should. 1 when it could not be made, or when a block could not be read. Each of those is named, those past the end of SOURCE are counted, the rest is copied, and the original ends with 0 then.

## Notes

A new image does not cost an older one in the file DEST. It is written to the file DEST.new-1 (or another number), and gets the name, the owner, and the mode of the older one when it is whole. A symbolic link stays, and other hard links keep the older image. When blocks are missing, both files stay, and their names are shown. The disk needs room for both. Where no such file can be made, a packed image is read into memory before DEST is written over, and `-r` and `-Q` refuse, unless DEST is empty. With `-c`, or on a device, DEST is changed in place. The original writes over DEST at once.

An image in the QCOW2 format that another program made can lack blocks of zeros, and one of this program lacks blocks that could not be read. Both are refused when DEST is a device, or is there already with `-c`, because DEST would keep what it has in these places. The original corrupts files so. An image of another program can be restored by way of a new raw file:

```
    e2image -r QCOW2 RAW
    e2image -r RAW DEVICE     when the image was made without -a
    e2image -ra RAW DEVICE    when it was made with -a
```

Without `-a` the image has no data of files, and only restores the metadata of the volume that it was made of. Then `-ra` would write zeros over all files. For an image that lacks blocks that could not be read, there is no such way, because the raw file has zeros for them.

DEST cannot be SOURCE, also under another name, a loop device over it, the file behind it, or a disk that has it as a partition. Neither can it be a device that is mounted or otherwise in use, or one that is smaller than the volume. The original writes over all of these. Without `/sys`, two partitions of one disk are refused as well, and without `/proc/partitions`, too, any two devices.

The list of damaged blocks is copied whole. The original leaves out what follows the first twelve.

Moving a volume within a device, and the options `-I`, `-s`, `-o`, and `-O` are not supported. Neither are images in the QCOW2 format that are compressed or encrypted, or that need another image, as SOURCE. A packed image of a damaged volume is refused when a group has its tables outside the volume, and so is one that would hold more than 4 GiB of tables. Use `-r` for those.

## Related

[debugfs(8)](debugfs.md), [dumpe2fs(8)](dumpe2fs.md), [e2fsck(8)](e2fsck.md)

[Manual page](../../userland/man/pages/man8/e2image.8) · [All commands](README.md)
