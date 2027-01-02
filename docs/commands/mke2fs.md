<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mke2fs.1. Do not edit it by hand. -->

# mke2fs

Create an ext2, ext3, or ext4 file system.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [61 test cases](../../userland/mke2fs/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

Make an ext4 file system in a file of 2 GiB, with a label and 1% kept for root.

```sh
mke2fs -t ext4 -L data -m 1 backup.img 2g
```

Show what would be made, and write nothing.

```sh
mke2fs -t ext4 -n backup.img
```

## Usage

```
mke2fs [OPTIONS] IMAGE [SIZE]
```

Create an ext2, ext3, or ext4 file system on a block device or in an image file. Without `-t` it is ext2, and with `-j` or `-J` it is ext3. An image that does not exist is made when SIZE is given, and one that is too short grows. SIZE counts blocks of 1 KiB, or of the size that `-b` gives, unless it ends in s for sectors, k, m, g, or t.

An image that is mounted, used for swapping, or claimed by another program is refused before anything is written. Its old contents are lost.

What a file system has comes from `/etc/mke2fs.conf`, by the type and by the usage types of `-T`. Without that file, the settings of Debian 13 apply:

- Every type has `sparse_super`, `large_file`, filetype, `resize_inode`, `dir_index`, and `ext_attr`.
- ext3 adds `has_journal`.
- ext4 adds `has_journal`, extent, `huge_file`, `flex_bg`, `metadata_csum`, `metadata_csum_seed`, 64bit, `dir_nlink`, `extra_isize`, and `orphan_file`.
- Inodes have 256 bytes, and blocks have 4 KiB with an inode for every 16 KiB. Below 512 MiB, blocks have 1 KiB with an inode for every 4 KiB, and below 3 MiB an inode for every 8 KiB. From 4 TiB there is an inode for every 32 KiB.

## Options

- **`-b BYTES`**\
  Use blocks of this size, a power of 2 from 1024 to 65536. After a minus sign it is the least size, and mke2fs.conf may give a larger one. Most systems cannot mount blocks that are larger than a page of memory

- **`-C BYTES`**\
  With the feature bigalloc, give files clusters of this size, a power of 2 from the size of a block to 256 MiB (default 16 blocks). It takes shorter maps and lists to say where a large file is, and even the smallest file has a whole cluster

- **`-c`**\
  Read every block first, and set those aside that cannot be read, so that no file gets them. Given twice, or as `-cc`, write four patterns to each block as well, and read them again. Its old contents are gone then, so this is refused with an undo file, and with `-S`. Blocks that the first superblock and the descriptors need have to be good

- **`-D`**\
  Accepted for the direct transfers of the reference. What is written here is on the device before mke2fs ends in any case

- **`-d DIR`**\
  Copy the files in DIR to the new file system: folders, contents with their holes, links, devices, owners, permissions, times, and extended attributes. DIR is read before anything is written. The root directory keeps its own owner, permissions, and times. With `SOURCE_DATE_EPOCH` no time is later than that

- **`-E LIST`**\
  Set extended options, separated by commas. They are listed below. Several of these lists add up, and of two values for one option the last counts

- **`-e ACTION`**\
  On an error, have the kernel continue, remount-ro, or panic

- **`-F`**\
  Do not ask before replacing what is there. The question is asked only on a terminal, and names the kind of file system or partition table that was found. Other contents, such as text, are replaced without a question. This does not allow formatting an image that is in use. A type that mke2fs.conf does not define is made all the same

- **`-G COUNT`**\
  Keep the bitmaps and the inode tables of this many groups together, a power of 2 (default 16). This needs `flex_bg`

- **`-g BLOCKS`**\
  Put this many blocks in a group, a multiple of 8 from 256 to 8 for each byte of a block, and no more than 65528

- **`-I BYTES`**\
  Set the inode size, a power of 2 from 128 to the size of a block. Inodes of 128 bytes hold no dates after January 2038

- **`-i BYTES`**\
  Make one inode for this many bytes, from 1024 to 67108864

- **`-J LIST`**\
  Add a journal with these settings, separated by commas. `size=MIB` is its size, from 1024 to 10240000 blocks and at most half of what the tables of the file system leave. `fast_commit_size=KIB` is the part for fast commits, on top of that, which `fast_commit` uses. `location=BLOCK` puts it at this block, or at a byte with a unit such as 512M. `device=NAME` uses the journal on another device, or in a file, that `-O` `journal_dev` made before with blocks of the same size. It must be empty, no other file system may use it, and it cannot be the device of the new file system itself

- **`-j`**\
  Add a journal, which makes ext2 into ext3. Its size follows from that of the file system

- **`-L LABEL`**\
  Store up to 16 bytes of the volume name

- **`-l FILE`**\
  Set the blocks aside whose numbers FILE has, one at the start of each line, as [badblocks(8)](badblocks.md) writes them. They are for the size of the blocks that the new file system gets. One that is out of its range is ignored with a message

- **`-M DIR`**\
  Record DIR as the last mount point

- **`-m PERCENT`**\
  Reserve this share of blocks, up to 50 (default 5)

- **`-N COUNT`**\
  Request this many inodes, rounded up by group

- **`-n`**\
  Show the layout without writing. IMAGE must exist, as for the reference

- **`-O LIST`**\
  Add these features, separated by commas, after those of the type. A caret in front removes one, and none removes all before it. Several of these lists add up. The features are listed below

- **`-o SYSTEM`**\
  Record linux, hurd, freebsd, lites, or a number as the creator. A file system for the Hurd has no filetype, `huge_file`, or `metadata_csum`

- **`-q`**\
  Suppress progress output

- **`-R LIST`**\
  The old name of `-E`

- **`-r 1`**\
  Make a file system of this revision, the only one there is here

- **`-S`**\
  Write the superblocks and the group descriptors alone, with the layout that the other options give, and discard nothing. This is the last resort for a volume that lost all of its superblocks. The options have to be those that it was made with, `-b` above all, and with `metadata_csum` also its UUID for `-U`. Run [e2fsck(8)](e2fsck.md) right after it. Keep a copy of the volume first, or use `-z`: with another layout than before, the files can be lost. With `-c`, a bad block that would move a bitmap or an inode table is an error that names the block, and nothing is written. When the volume was made without that block, name it with `-l`

- **`-T LIST`**\
  Name usage types of mke2fs.conf, separated by commas. Debian has small, floppy, big, huge, news, largefile, largefile4, and hurd. Without this option the size decides

- **`-t TYPE`**\
  Make ext2, ext3, ext4, or another type that mke2fs.conf defines. Without this option it is ext2, or ext3 when a journal is asked for

- **`-U UUID`**\
  Use this UUID, or random, time, or clear. A time UUID is a random one, which does not reveal a hardware address

- **`-v`**\
  Show more of the layout

- **`-z FILE`**\
  Keep what is overwritten in FILE, which must not exist yet, so that [e2undo(8)](e2undo.md) can bring it back. An empty word stands for mke2fs-IMAGE.e2undo in the folder that `E2FSPROGS_UNDO_DIR` or `undo_dir` in mke2fs.conf names, or else in `/var/lib/e2fsprogs`. The variable comes first, and the word none there stands for no undo file. An earlier file of that name is replaced. With an undo file, the blocks of the device are not discarded

- **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

### Extended options

- **`assume_storage_prezeroed[=0|1]`**\
  Trust that the device holds only zeros, and do not clear the inode tables

- **`discard`**, **`nodiscard`**\
  Whether to discard the blocks of the device first (default discard)

- **`encoding=utf8`**\
  Take names for UTF-8, and have the kernel find them in either case in a directory that has the flag for it. This adds casefold

- **`encoding_flags=strict|nostrict`**\
  Whether to refuse names that are not in the encoding (default nostrict)

- **`hash_seed=UUID`**\
  Use this seed for the hashes of directories instead of a random one

- **`lazy_itable_init[=0|1]`**\
  Leave inode tables for the kernel to clear after the first mount. This is on by default where the kernel can do it, and needs `metadata_csum` or `uninit_bg`

- **`lazy_journal_init[=0|1]`**\
  Do not clear the journal (default 0)

- **`mmp_update_interval=SECONDS`**\
  With mmp, have a host that mounted it write a sign this often, up to 300 (default 5)

- **`no_copy_xattrs`**\
  Leave the extended attributes of the files of `-d` behind

- **`num_backup_sb=0|1|2`**\
  With `sparse_super2`, keep this many copies of the superblock (default 2)

- **`offset=BYTES`**\
  Start the file system at this byte of IMAGE, and leave what is before it as it is. On a terminal, mke2fs asks before it replaces what is known at the start of IMAGE or at this byte

- **`orphan_file_size=SIZE`**\
  Set the size of the orphan file, in blocks, or in bytes with a unit

- **`packed_meta_blocks[=0|1]`**\
  Put the bitmaps and the inode tables of all groups at the start (default 0). This needs `flex_bg`

- **`quotatype=TYPES`**\
  With quota, what is counted: usrquota, grpquota, and prjquota, separated by colons (default usrquota:grpquota, and prjquota with project). prjquota adds project

- **`resize=BLOCKS`**\
  Leave room for the group descriptors of a file system that grows to this size (default 1024 times the size). This adds `resize_inode`, and is refused with `meta_bg`, which needs no such room

- **`root_owner[=UID:GID]`**\
  Give the root directory to this user and group, or to those who run the command

- **`root_perms=MODE`**\
  Set the permissions of the root directory, in octal (default 755)

- **`stride=BLOCKS`**, **`stripe-width=BLOCKS`**\
  Record the layout of a RAID, by which bitmaps are spread over its disks

- **`test_fs`**\
  Mark the file system as one for tests of the kernel

### Features

64bit, bigalloc, casefold, `dir_index`, `dir_nlink`, `ea_inode`, encrypt, `ext_attr`, extent, `extra_isize`, `fast_commit`, filetype, `flex_bg`, `has_journal`, `huge_file`, `inline_data`, `journal_dev`, `large_dir`, `large_file`, `meta_bg`, `metadata_csum`, `metadata_csum_seed`, mmp, `orphan_file`, project, quota, `resize_inode`, `sparse_super`, `sparse_super2`, `stable_inodes`, `uninit_bg`, and verity.

`inline_data` keeps the contents of small files and directories in their inodes. `journal_dev` makes a journal and nothing else, for `-J` device.

Breenix writes a file system as mkfs.ext4 makes it, and one with `uninit_bg`, `meta_bg`, or `sparse_super2`. It only reads one with `ea_inode`, `fast_commit`, `inline_data`, `large_dir`, mmp, project, quota, or verity, and one whose journal is on another device. It does not mount one with bigalloc, casefold, or encrypt, with blocks above 4 KiB, or with 2^32 blocks or more.

## Environment

- **`E2FSPROGS_UNDO_DIR`**\
  The folder for the undo file of `-z` with an empty word, and for that of `force_undo` in mke2fs.conf. It comes before `undo_dir` there

- **`MKE2FS_CONFIG`**\
  The file to read instead of `/etc/mke2fs.conf`

- **`MKE2FS_SKIP_CHECK_MSG`**\
  Do not tell when the file system will be checked

- **`SOURCE_DATE_EPOCH`**\
  Seconds since 1970 to use as the time of creation

## Files

- **`/etc/mke2fs.conf`**\
  Has the sections defaults, `fs_types`, devices, and options. Read are `base_features`, blocksize, `creator_os`, `default_features`, `default_mntopts`, discard, `enable_periodic_fsck`, errors, features, `flex_bg_size`, `force_undo`, `fs_type`, `hash_alg`, `inode_ratio`, `inode_size`, `journal_location`, `lazy_itable_init`, `lazy_journal_init`, options, `packed_meta_blocks`, `proceed_delay`, `reserved_ratio`, `undo_dir`, `usage_types`, and `warn_y2038_dates`

## Limits

A file system has fewer than 2^32 blocks, which is 16 TiB with blocks of 4 KiB.

These are refused:

- an archive for `-d`, which takes a folder; unpack it first, with [unshare(1)](unshare.md) where its owners count
- revision 0, which systems before 1995 had, for `-r` and `-E` revision
- `make_hugefiles` in mke2fs.conf

`sync_kludge` in mke2fs.conf has no effect, because everything is written once at the end. A number or a word of mke2fs.conf that is wrong is refused, where the reference may use its default. `-c` reads the blocks before they are discarded, and with `-S` none are discarded, where the reference does that first in both cases.

The reference forgets all but the last list of `-E`. After `-E` `offset=SIZE` `-E` nodiscard it writes from the start of the disk, over what is there. Here each list counts.

`-d` copies the attributes whose names start with user, trusted, security, or system. Those of another system, such as macOS, stay behind. An image that is itself in DIR is refused, and so is a file or a link named lost+found at the top of DIR, because the new file system has a folder with that name. Without `ext_attr`, no attributes are copied. With quota, the files of `-d` count from the start, where the reference leaves that to e2fsck.

A file of DIR that is replaced by another, or by a link, after its folder was read is not copied, and mke2fs stops. One that got shorter before anything was written is copied as it is then. If it gets shorter later, zeros follow, and mke2fs says so and exits with 1. A file with 2 TiB or more of data needs `huge_file`.

The reference does not ask before it writes at an offset, over whatever is there. When `force_undo` in mke2fs.conf asks for an undo file, one is written here, also when `undo_dir` there is none and `E2FSPROGS_UNDO_DIR` names a folder. The reference wrote none with that setting in any run. A file that cannot be made is an error here, unless IMAGE is new.

## Related

[mkfs.ext2(1)](mkfs.ext2.md), [mkfs.ext3(1)](mkfs.ext3.md), [mkfs.ext4(1)](mkfs.ext4.md), [e2fsck(1)](e2fsck.md), [dumpe2fs(8)](dumpe2fs.md), [tune2fs(8)](tune2fs.md)

[Manual page](../../userland/man/pages/man1/mke2fs.1) · [All commands](README.md)
