<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fsck.ext4.1. Do not edit it by hand. -->

# fsck.ext4

Check or repair an ext2, ext3, or ext4 file system.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [5 test cases](../../userland/fsck-ext4/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Journal](#journal) · [Repairs](#repairs) · [Copies](#copies) · [Shared blocks](#shared-blocks) · [Doubtful types](#doubtful-types) · [Link counts of zero](#link-counts-of-zero) · [Exit status](#exit-status) · [Environment](#environment) · [Limits](#limits) · [Related](#related)

## Examples

Check an image without changing it.

```sh
fsck.ext4 -fn backup.img
```

Repair without questions what can be repaired safely.

```sh
fsck.ext4 -p /dev/sdb1
```

## Usage

```
fsck.ext4 [-fvV] [-n|-p|-y] [-b BLOCK] [-B SIZE] IMAGE
```

Check an ext2, ext3, or ext4 file system on a block device or in an image file. Without a repair mode, ask before each change. e2fsck, fsck.ext2, fsck.ext3, and fsck.ext4 are the same program, and read from the image what it is.

A volume that is marked clean is only reported, unless `-f` is given, or it was mounted too often or too long ago since its last check. A question is answered with `y` and Enter, `n` and Enter, or `a` and Enter for yes to this question and to every later one. Enter alone is yes, and the end of the input is no.

The repairs are written together at the end of the check. If the image has been mounted by then, it is not changed, and the status is 4. Copies of blocks and new lists of blocks go to free blocks first, then the inodes that lead to them are written, and the maps last. So a check that is cut short leaves each file with the blocks that it had or with the new ones, and the next check goes on from there. Only where no block is free for a new list of blocks is an old one written over.

## Options

- **`-b BLOCK`**\
  Go by the copy of the superblock in this block. A block that holds none is refused with status 8, and nothing is changed. Without `-B` each size of blocks is tried. With it, the volume must have blocks of that size.

- **`-B SIZE`**\
  Look for copies of the superblock with blocks of this many bytes alone. A size that no volume has is refused.

- **`-f`**\
  Inspect even a clean file system

- **`-n`**\
  Read only and decline repairs

- **`-p`**\
  Apply safe repairs without questions, and stop at a problem that needs a decision

- **`-y`**\
  Accept proposed repairs

- **`-a`**\
  The same as `-p`

- **`-v`**\
  At the end of a full check, count the files by their types, and say how they lie, in place of the one line

- **`-V`**\
  Show the version of the original whose words this check uses, and stop

- **`-r`**\
  Nothing. It has no effect in the original either.

- **`--help`**\
  Show this guide

- **`--version`**\
  Show the package version

## Journal

A volume that was not unmounted has changes in its journal that are not in their places yet. Before anything else they are copied there, except with `-n`, which says so and checks the volume as it is. Transactions are copied up to the last one that was written whole. The checksums of the journal are checked where it has them. A block of data that fails its own is not copied. A transaction whose list of blocks, or of blocks given up, is damaged ends the replay before it. After damage the errors are said, and a full check follows, or with `-p` the check stops with status 4.

When a damaged journal may give up a block that a file has now, copying the older contents there could destroy the file. Then nothing is copied, the journal stays, and the check ends with status 4. The original copies the block. A file with a count of links of zero counts when a directory names it. The journal is also left when it asks for a feature that this check does not know, with status 8, and when the image has been mounted since the check began.

A journal that cannot be read is taken away, and a new one is made. When the superblock says that there are changes in it, or is a copy that is too old to tell, those would be lost. Then `-p` stops with status 4 and changes nothing, and the other modes ask.

## Repairs

These are found and repaired:

- files that were deleted or cut short while they were open, from the list in the superblock and from the orphan file
- a damaged superblock and damaged group descriptors, as [Copies](#copies) says
- wrong sizes, counts of blocks, times of deletion, flags, types, and checksums of inodes, and pointers to blocks outside the volume
- blocks that more than one file claims, as [Shared blocks](#shared-blocks) says
- a damaged tree of extents or list of blocks: the entries that can be true stay, and only the others are taken away. A block of pointers counts as one while some that are near each other in it lead to blocks near each other.
- damaged attributes: those that can be read stay
- checksums of extent blocks, of directory blocks, and of blocks of attributes
- directory entries that name an unused or impossible inode, have a wrong file type, or have a name that is empty or holds a slash
- a damaged block of a directory: each entry that can be read in it stays
- a directory with a hole, and one without its "." or ".." entry, or with a wrong one
- a name that stands twice in a block of a directory: one of the two gets a \~ and a number at its end
- a damaged index of a directory: the index is taken away, and the names stay
- a damaged or missing root directory, journal, resize inode, or list of orphans, which are made again
- files and directories that no directory names, which go to *lost+found* with # and their number as the name, a missing *lost+found*, and one that is no directory. When a file there has the name already, \~ and a number follow. The original makes a second entry with the same name.
- a file with a count of links of zero that a directory names: it gets its count back, as [Link counts of zero](#link-counts-of-zero) says
- wrong counts of links, wrong maps of blocks and inodes, and wrong totals and checksums of a group or of the volume

A problem that this check cannot settle surely is told with `LEFT AS IT IS.`, also with `-y`, and what depends on it is not changed. The volume is then marked so that the next check is a full one, and the status is 4. When blocks could be freed that something still uses, the maps are not repaired, and the check says that it ends there. On a terminal, control characters in the names of files and in the label of the volume are spelled out.

## Copies

Some groups hold a copy of the superblock and of the descriptors of all groups. When the first ones are damaged, a sound copy stands in, and all is counted again. With `-p` the check stops instead, with status 8 or 4.

A copy is looked for where [mke2fs(1)](mke2fs.md) puts it for each size of blocks, and in groups as small as the damaged superblock says. It must name the group that it stands in, so that an image of another volume in a file is not taken for one. Copies of a volume that was on the device before can be left as well: those with the UUID that the damaged superblock still has count first, then those of the volume that was made last, and then those that more others agree with. When no copy is found, the status is 8, and `-b` can name one.

What a copy of the descriptors says of the use of a group is as old as the volume. The first ones still count where their checksums are right, and a copy with a wrong checksum does not count. Without checksums, the places of the bitmaps and the inodes are those that most of the first one and up to 8 copies give. When as many say something else, nothing is changed, and the status is 4.

## Shared blocks

Each file gets a copy of its own of the blocks that another one claims too, or that the volume needs for itself. The files are listed with their times, because at most one of them has the data that belongs there.

When there is no room for all copies, the check says how many blocks they need and how many are free. Then nothing at all is changed, and the status is 4. The original deletes such a file, with `-y` too. When a file is not to have a copy, the check asks whether to delete it. With `-y` it gets one.

## Doubtful types

One wrong bit makes a socket or a directory of a file, and what it holds would be lost with the type. The names in directories, the extents, and the contents say what an inode was. When they agree, it gets its type back, and keeps its data. The original goes by the type, and clears the size and frees the data.

A symbolic link without a target is a file, unless its name in a directory says that it is a link. One that lies in a block of its own, and whose size is wrong, stays a link when it has all permissions, as Linux gives them.

A file whose permissions were damaged with its type can be read and written by its owner alone afterwards. An inode without a type, and without a sign of one, is cleared, and so is one of which nothing can be true, such as an inode of random bytes.

## Link counts of zero

An inode with a count of links of zero is a file all the same when a directory names it, or when one that cannot be read might, whatever the map of inodes says. It gets its count and its place in the map back. The original removes the name and frees the blocks.

Only a time of deletion in the inode shows that the file was deleted: then the name goes. A deleted file without that time that still has its name comes back here, and can be deleted again. If its blocks belong to another file by now, they are claimed twice, and each of the two gets a copy.

A file in the list of files that were open is deleted when its count is zero and the checksum of the inode fits. On a volume without checksums it is kept when a directory names it.

## Exit status

- **`0`**\
  The image is clean

- **`1`**\
  Errors were repaired

- **`4`**\
  Errors are left

- **`8`**\
  The image could not be opened or read, has a feature that is not supported, or is in use

- **`12`**\
  The check was given up, and errors are left

- **`16`**\
  The command line is wrong

## Environment

- **`E2FSCK_TIME`**\
  Seconds since 1970 to use as the time of the check

## Limits

A volume with a feature that this check does not know is refused, and nothing is written: bigalloc, casefold, `ea_inode`, encrypt, `inline_data`, `journal_dev`, mmp, project, quota, `shared_blocks`, `stable_inodes`, and verity, and a journal with fast commits to replay. A journal on another device is not looked for: the status is 12, as that of the original is when it cannot find one.

These are told and left, where the original repairs them:

- an inode with data and an impossible type, or whose type and names disagree, when nothing else says which of them is right
- bitmaps and inode tables in impossible places that every copy of the descriptors gives too
- an inode that keeps its data in itself on a volume without that feature

Then every other repair could be a guess. The check ends there, and only the mark that asks for a full check is written.

When a name leads to an inode that its group says was never used, the check begins again. If blocks were taken by then, it forgets those repairs, because the inode may have the same blocks, and asks about them again. When something hides which blocks are in use, and blocks were taken, nothing is changed.

When a journal is there that the superblock does not know of, but says has to be replayed, it is replayed. The original takes it away, with the changes in it. When inodes have blocks of attributes and the superblock says that there are none, its flag is set again. The original clears the attributes.

The options `-c`, `-C`, `-d`, `-D`, `-E`, `-F`, `-j`, `-k`, `-l`, `-L`, `-t`, and `-z` are missing, and are refused: bad blocks are not looked for, progress is not shown, directories are not packed, and what is changed is not kept for [e2undo(8)](e2undo.md). A question needs Enter behind its answer, which the original does without.

Whether a name lies in the right part of a directory's index is not checked, only the structure of the index, because the published format does not define the hash. So a damaged hash in an index can hide names, and stays unseen. The seed of the hashes is compared with the copy of the superblock, where there is one. The hash of an attribute is not defined either, and is not checked: a damaged one stays. The original makes a damaged index again, and here the directory works without one.

A journal with a damaged superblock is emptied by the original's `-p`, where this one stops. After a damaged journal its next transaction can have a higher number than the original gives it, and the count of KiB written that the superblock keeps can differ by a few. A volume that the Hurd made is checked by the rules of Linux.

## Related

[fsck(1)](fsck.md), [mke2fs(1)](mke2fs.md), [dumpe2fs(8)](dumpe2fs.md), [tune2fs(8)](tune2fs.md)

[Manual page](../../userland/man/pages/man1/fsck.ext4.1) · [All commands](README.md)
