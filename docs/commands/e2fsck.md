<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/e2fsck.1. Do not edit it by hand. -->

# e2fsck

Check or repair an ext2, ext3, or ext4 file system.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in 58 of its [59 test cases](../../userland/e2fsck/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Journal](#journal) · [Repairs](#repairs) · [Copies](#copies) · [Shared blocks](#shared-blocks) · [Doubtful types](#doubtful-types) · [Link counts of zero](#link-counts-of-zero) · [Exit status](#exit-status) · [Signals](#signals) · [Environment](#environment) · [Limits](#limits) · [Related](#related)

## Examples

Check an image without changing it.

```sh
e2fsck -fn backup.img
```

Repair without questions what can be repaired safely.

```sh
e2fsck -p /dev/sdb1
```

Check a file system by its label even if it is clean, and show the progress.

```sh
e2fsck -f -C 0 LABEL=home
```

Look for bad blocks too, and keep those that are already known.

```sh
e2fsck -fck /dev/sdb1
```

## Usage

```
e2fsck [-cDfFktvV] [-n|-p|-y] [-b BLOCK] [-B SIZE] [-C FD] [-E WORDS] [-j DEVICE]
       [-l|-L FILE] [-z FILE] DEVICE
```

Check an ext2, ext3, or ext4 file system on a block device or in an image file. `LABEL=NAME`, `UUID=ID`, and the like name the device that has them. Without a repair mode, ask before each change. e2fsck, fsck.ext2, fsck.ext3, and fsck.ext4 are the same program, and read from the image what it is.

A volume that is marked clean is only reported, unless `-f` is given, or it was mounted too often or too long ago since its last check. On a terminal a question is answered with one key: `y` or Enter for yes, `n` for no, and `a` for yes to this question and to every later one. Control-C ends the check with status 32. Then nothing of what it found is written, and only a journal that was replayed before stays so. Questions need a terminal for the input and the output.

A volume that is mounted, for reading too, is checked only with `-n`, and anything else ends with status 8. The original also repairs one that is mounted for reading.

The repairs are written together at the end of the check. If the image has been mounted by then, it is not changed, and the status is 4. Copies of blocks and new lists of blocks go to free blocks first, then the inodes that lead to them are written, and the maps last. So a check that is cut short leaves each file with the blocks that it had or with the new ones, and the next check goes on from there. Only where no block is free for a new list of blocks is an old one written over.

## Options

- **`-b BLOCK`**\
  Go by the copy of the superblock in this block. A block that holds none is refused with status 8, and nothing is changed. Without `-B` each size of blocks is tried. With it, the volume must have blocks of that size.

- **`-B SIZE`**\
  Look for copies of the superblock with blocks of this many bytes alone. A size that no volume has is refused.

- **`-c`**\
  Have [badblocks(8)](badblocks.md) read every block of the device, and list those that are damaged in the first inode, so that no file gets them. A file that has one gets a block in its place, with what could be read. Where nothing can be read of a block, the check asks whether to go on without it, and the new block then holds zeros. Given twice, badblocks writes to each block as well, and puts back what was there.

- **`-C FD`**\
  Write how far the check is to this descriptor, in lines with the number of the pass, what is done, how much there is, and the device. For 0 show a bar on the terminal instead. A minus sign before the number shows nothing until SIGUSR1 comes.

- **`-D`**\
  Make each directory as short as its names allow. The names in a directory without an index are put in the order of their inodes, and a directory of more than one block gets a new index, where the volume has indexes. A directory whose index is damaged stays as it is when that is not repaired.

- **`-E WORDS`**\
  Take these words, separated by commas:

  - **`journal_only`**\
    Replay the journal, and check no more

  - **`discard`**\
    Tell the device after a check that found nothing to repair, or repaired all, which blocks are free

  - **`nodiscard`**\
    Do not, which is the default

  - **`bmap2extent`**\
    Give the files with blocks of pointers trees of extents

  - **`fixes_only`**\
    Only repair. This cannot stand with `-D` or bmap2extent.

  - **`ea_ver=2`**\
    The version of attributes that every volume has by now

  - **`unshare_blocks`**\
    Give each file of a volume whose files share blocks (`shared_blocks`) its own. The volume can then be written. When there is no room for that, nothing is changed

  `no_optimize_extents`, `inode_count_fullmap`, `no_inode_count_fullmap`, `readahead_kb=SIZE`, and `check_encoding` change nothing: they choose how the original spends memory, or turn on or off what this check does not do.

- **`-f`**\
  Inspect even a clean file system

- **`-F`**\
  Have the system write what it keeps of the device and forget it, so that all is read from the disk. An image in a file is only written back

- **`-j DEVICE`**\
  Find the journal on this device. Without this option a journal that is not on the volume itself is looked for by its UUID.

- **`-k`**\
  With `-c`, keep the damaged blocks that are listed already

- **`-l FILE`**\
  List the blocks of FILE as damaged too, with one number at the start of each line, as badblocks writes them for the size of the volume's blocks. When the list that is there cannot be read, nothing can be added to it, also with `-k`: the status is 8, and nothing is changed. `-L` and a `-c` alone make a new one.

- **`-L FILE`**\
  The same, and list no others

- **`-n`**\
  Read only and decline repairs

- **`-p`**\
  Apply safe repairs without questions, and stop at a problem that needs a decision

- **`-t`**\
  At the end, show the most memory that the check had, the time that it took by the clock, in the program, and in the kernel, and how much was read and written. Given twice, show the same for each pass.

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

- **`-z FILE`**\
  Keep what blocks hold before they are written in the new file FILE, from which [e2undo(8)](e2undo.md) brings it back. The command for that is printed. When FILE is an empty word, the file is e2fsck-DEVICE.e2undo in the folder that `E2FSPROGS_UNDO_DIR` names, or else in `/var/lib/e2fsprogs`. FILE must not be there yet, where the original adds to an older one, and when it cannot be made, nothing is changed, where the original goes on without it. What was kept is on the disk before anything is written over, so that it also serves after a check that was cut short, as e2undo `-f`. A journal on a device of its own is not part of FILE, so with this option nothing is written to it, and a volume whose changes are still in such a journal is left as it is. This option cannot stand with `-E` discard.

- **`--help`**\
  Show this guide

- **`--version`**\
  Show the package version

## Journal

A volume that was not unmounted has changes in its journal that are not in their places yet. Before anything else they are copied there, except with `-n`, which says so and checks the volume as it is. Transactions are copied up to the last one that was written whole. The checksums of the journal are checked where it has them. A block of data that fails its own is not copied. A transaction whose list of blocks, or of blocks given up, is damaged ends the replay before it. After damage the errors are said, and a full check follows, or with `-p` the check stops with status 4.

When a damaged journal may give up a block that a file has now, copying the older contents there could destroy the file. Then nothing is copied, the journal stays, and the check ends with status 4. The original copies the block. A file with a count of links of zero counts when a directory names it. The journal is also left when it asks for a feature that this check does not know, with status 8, and when the image has been mounted since the check began.

The fast commits (`fast_commit`) that follow the last transaction are done as well, up to the first one that is not whole. All of their records together say which files, names, and blocks there are at the end, so a file can lose its last name and get another one. What they change goes to the journal as one more transaction before anything is written to its place. A full check always follows, in the same run, or in the next one when this one is cut short. A record in them that cannot be true of the volume is left out, with what hangs on it, and a line says how many there were: `-p` goes on, and the other modes ask first. When the volume is too damaged to follow them, `-p` stops with status 4, and the other modes ask whether to leave them all out.

When they change a directory that ignores case (casefold), none of them is done in any mode. They stay in the journal, the status is 12, and a line says to mount the volume with Linux, which replays them.

A journal on a device of its own is replayed and emptied in the same way, but only when it names this volume, by its UUID, as its one user, and when each superblock in its changes has this UUID too. Else nothing is written to the volume or to the journal, also with `-y` and `-j`, and the check says to which volume the journal belongs. The same goes for a device that is not found, and for a journal whose superblock is of the first version, which does not say who uses it. A copy of a volume that has the same UUID cannot be told from it.

A journal that cannot be read is taken away, and a new one is made. When the superblock says that there are changes in it, or is a copy that is too old to tell, those would be lost. Then `-p` stops with status 4 and changes nothing, and the other modes ask.

## Repairs

A change by tune2fs `-I` or by resize2fs that was cut short is finished first, from the copy that it made, and a full check follows. With `-n` the volume is checked as it will be, and the status is 4. When that copy is damaged, the change is given up: the volume stays as it was before, as long as its old descriptors and tables are whole. Else a backup of the superblock is used whose descriptors belong to it, and when there is none, nothing is changed, and the check says so.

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
- a damaged index of a directory, also one that leads to the wrong block for a name: a new one is made, and the names stay. A directory of more than two blocks without an index gets one.
- a damaged or missing root directory, journal, resize inode, or list of orphans, which are made again
- garbage in an inode among the first 10 that the volume does not use, also a type alone: the inode is cleared wherever the original clears it. The one for a boot loader may have blocks.
- files and directories that no directory names, which go to *lost+found* with # and their number as the name, a missing *lost+found*, and one that is no directory. When a file there has the name already, \~ and a number follow. The original makes a second entry with the same name.
- a file with a count of links of zero that a directory names: it gets its count back, as [Link counts of zero](#link-counts-of-zero) says
- wrong counts of links, wrong maps of blocks and inodes, and wrong totals and checksums of a group or of the volume
- the files of quota, when they are missing or damaged, or say something else than what each user, group, and project has: they are written again. `-p` writes one only when all of the file can be read, and the index in it leads to every record once. It corrects the counts, adds a record for each who has files and none, and keeps every limit. Else it leaves the file as it is, says so, and stops with status 4, where the original writes it anew. `-y`, or a yes, writes a damaged one again with the limits from every block that still reads as a list of them, also when the index no longer leads there, where the original loses them. It says for how many IDs limits were found, and that others may be lost. When there is no room for the new file, that is an error that is left. When the superblock names another inode for one of them than it can be, that inode is not touched, where the original takes it for the file and can clear a directory

A problem that this check cannot settle surely is told with `LEFT AS IT IS.`, also with `-y`, and what depends on it is not changed. The volume is then marked so that the next check is a full one, and the status is 4. When blocks could be freed that something still uses, the maps are not repaired, and the check says that it ends there. On a terminal, control characters in the names of files and in the label of the volume are spelled out.

## Copies

Some groups hold a copy of the superblock and of the descriptors of all groups. When the first ones are damaged, a sound copy stands in, and all is counted again. With `-p` the check stops instead, with status 8 or 4.

A copy is looked for where [mke2fs(1)](mke2fs.md) puts it for each size of blocks, and in groups as small as the damaged superblock says. It must name the group that it stands in, so that an image of another volume in a file is not taken for one. Copies of a volume that was on the device before can be left as well: those with the UUID that the damaged superblock still has count first, then those of the volume that was made last, and then those that more others agree with. When no copy is found, the status is 8, and `-b` can name one.

What a copy of the descriptors says of the use of a group is as old as the volume. The first ones still count where their checksums are right, and a copy with a wrong checksum does not count. Without checksums, the places of the bitmaps and the inodes are those that most of the first one and up to 8 copies give. When as many say something else, nothing is changed, and the status is 4.

When the descriptor of a group is damaged with every copy of it, its bitmaps and inodes are looked for where the descriptors of other groups, or the layout of a new volume, let them be. What lies there counts when the inodes have the right checksums, or, without checksums, when those in use are the ones that the bitmap names. A group without any files counts only when the superblock says that so many inodes are free. The original gives the group a new and empty table, and loses the files. A group that is not found, as can be after a volume has grown, is told and left, with status 4.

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

- **`32`**\
  The user ended the check

## Signals

SIGUSR1 has a check show how far it is, as `-C` says, and SIGUSR2 has it stop that. SIGINT and SIGTERM end the check as Control-C does, and end [badblocks(8)](badblocks.md) too, which puts back the blocks that it is writing to.

## Environment

- **`E2FSCK_TIME`**\
  Seconds since 1970 to use as the time of the check

## Limits

A volume with a feature that this check does not know is refused, and nothing is written. A device that is only a journal is refused too.

The contents of encrypted files, and the trees of hashes of verity, are not looked at. A name that is no UTF-8 is left in a directory without case, also when the volume forbids it.

These are told and left, where the original repairs them:

- an inode with data and an impossible type, or whose type and names disagree, when nothing else says which of them is right
- bitmaps and inode tables in impossible places that every copy of the descriptors gives too, when the group is not found without them
- an inode that keeps its data in itself on a volume without that feature

Then every other repair could be a guess. The check ends there, and only the mark that asks for a full check is written.

When a name leads to an inode that its group says was never used, the check begins again. If blocks were taken by then, it forgets those repairs, because the inode may have the same blocks, and asks about them again. When something hides which blocks are in use, and blocks were taken, nothing is changed.

When a journal is there that the superblock does not know of, but says has to be replayed, it is replayed. The original takes it away, with the changes in it. When inodes have blocks of attributes and the superblock says that there are none, its flag is set again. The original clears the attributes.

The option `-d`, which shows what the original does inside, is missing and refused. So are the words fragcheck, `optimize_extents`, and `ea_ver=1` of `-E`. [e2freefrag(8)](e2freefrag.md) and [filefrag(8)](filefrag.md) say how scattered a volume and its files are.

An inode above 10 that has blocks, although the superblock counts it among the reserved ones, ends the check with status 4: that count may be what is wrong. The original clears or changes such an inode, which can be a file.

When the directories in the only table of inodes say that they have other numbers, the descriptor leads to the wrong place, and the check ends with status 4 and repairs nothing. It ends in the same way when no directory shows that the table is in its place, and a reserved inode looks like a file. The original clears the reserved inodes there, which can be files. When the root is the only directory, a wrong number in it is repaired, unless the root is found where that number says that it is.

A damaged block that the volume needs for itself, such as one of its maps, is told and not listed. The original lists it, and does not move what is in it either. When such a block, or a block of pointers or extents, cannot be read at all, the check ends with status 8, and nothing is changed. The original also packs trees of extents without being asked, when it finds one with more levels than it needs. This check leaves it.

The original counts its memory in another way, so the figures of `-t` are not to be compared.

Names are in order in an index by a hash, `half_md4` or tea. The oldest kind, legacy, is published nowhere: an index of that kind is checked without the hashes, and becomes one of `half_md4` when it is made again.

A journal with a damaged superblock is emptied by the original's `-p`, where this one stops. After a damaged journal its next transaction can have a higher number than the original gives it, and the count of KiB written that the superblock keeps can differ by a few. A volume that the Hurd made is checked by the rules of Linux.

## Related

[fsck(1)](fsck.md), [mke2fs(1)](mke2fs.md), [badblocks(8)](badblocks.md), [dumpe2fs(8)](dumpe2fs.md), [tune2fs(8)](tune2fs.md)

[Manual page](../../userland/man/pages/man1/e2fsck.1) · [All commands](README.md)
