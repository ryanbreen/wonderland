<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/tune2fs.8. Do not edit it by hand. -->

# tune2fs

Show or change the settings of ext2, ext3, or ext4.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in 28 of its [29 test cases](../../userland/tune2fs/suite).

> [!NOTE]
> **What's missing:** Checksums of metadata (`metadata_csum`) on or off, larger inodes (`-I`), and a journal on another device. [Limits](#limits) has more.

## Usage

```
tune2fs [OPTIONS] IMAGE
```

Change what the superblock of a filesystem says, in every copy of it, and with the checksums of ext4. IMAGE is a file, a block device, or a device named as `LABEL=NAME` or `UUID=IDENTIFIER`. Options may be combined, and a number may be decimal, hexadecimal after 0x, or octal after 0.

## Options

- **`-l`**\
  Print the superblock. On a terminal, control characters in its text are spelled out. With other options, print it with the changes.

- **`-c MAX`**\
  Have the filesystem checked after MAX mounts, 16000 at most. 0 and `-1` turn that off, and random picks a number from 20 to 40.

- **`-C COUNT`**\
  Record COUNT as the number of mounts since the last check.

- **`-e ACTION`**\
  On an error, continue, remount-ro, or panic.

- **`-E OPTION[,...]`**\
  Set extended options: `stride=BLOCKS` and `stripe_width=BLOCKS` for RAID, `hash_alg=` legacy, `half_md4`, or tea for new directories, `mount_opts=TEXT` for mount options that the kernel adds, `mmp_update_interval=SECONDS`, `force_fsck` to have the next check look at everything, `test_fs` and `^test_fs` to say whether experimental kernel code may mount the filesystem, `encoding=` utf8 to allow directories that ignore case, and `encoding_flags=` strict or nostrict. Of several of these lists, only the last counts, as for the reference.

- **`-f`**\
  Give up a journal on another device, which still names this filesystem. When it holds changes, these are lost, and `-f` has to be given twice, with nothing else that `-O` changes. The disk then needs a check by e2fsck `-f`. This works also when the journal is gone, where the reference and [e2fsck(8)](e2fsck.md) stop: `tune2fs -f -f -O ^has_journal /dev/sdb1`.

- **`-g GROUP`**, **`-u USER`**\
  Let the group or the user, by number or by name, use the reserved blocks.

- **`-i N[dmsw]`**\
  Have the filesystem checked after N days, months of 30 days, seconds, or weeks. Without a unit, N counts days. 0 turns that off.

- **`-j`**\
  Add a journal, which makes ext2 into ext3.

- **`-J size=MIB`**\
  Add a journal of this size.

- **`-L NAME`**\
  Set the volume name, of up to 16 bytes.

- **`-m PERCENT`**, **`-r BLOCKS`**\
  Reserve up to half of the filesystem.

- **`-M DIRECTORY`**\
  Record where the filesystem was last mounted.

- **`-o [^]OPTION[,...]`**\
  Add default mount options, or remove them after a caret: debug, bsdgroups, `user_xattr`, acl, uid16, `journal_data`, `journal_data_ordered`, `journal_data_writeback`, nobarrier, `block_validity`, discard, and nodelalloc. Of the three for the journal, one replaces another. This option may be given once.

- **`-O [^]FEATURE[,...]`**\
  Add features, or remove them after a caret. What the disk needs for that is made at once, such as the journal of `has_journal`, the list of `orphan_file`, and the files of quota. After some changes the disk needs a check, and tune2fs says so. [Features](#features) tells which can be changed.

- **`-Q [^]KIND[,...]`**\
  Have the disk count and limit what each user (usrquota), group (grpquota), or project (prjquota) has, or stop that after a caret. The files are counted at once. Without prjquota, files can still have projects by the project feature, which stays when users and groups are counted or not, until ^prjquota or ^project takes it away. The reference takes it away with `-O` quota too.

- **`-T TIME`**\
  Record the time of the last check: now, or YYYYMMDD\[hh\[mm\[ss]]].

- **`-U UUID`**\
  Replace the identifier with a UUID, or with one that random, time, or clear makes.

- **`-z FILE`**\
  Keep what blocks hold before they are written in the new file FILE, from which [e2undo(8)](e2undo.md) brings it back. The command for that is printed. When FILE is an empty word, the file is tune2fs-DEVICE.e2undo in the folder that `E2FSPROGS_UNDO_DIR` names, or else in `/var/lib/e2fsprogs`. FILE must not be there yet, where the original adds to an older one, and when it cannot be made, nothing is changed, where the original goes on without it.

## Features

Of a disk that is not mounted, `-O` can add and remove `dir_index`, `extra_isize`, `fast_commit`, `has_journal`, `huge_file`, `large_file`, `metadata_csum_seed`, `orphan_file`, project, quota, read-only, and `dir_nlink`. It can add but not remove extent, `flex_bg`, `large_dir`, and `uninit_bg`, and it can remove `resize_inode`. filetype can be added and removed; with this, and without `resize_inode`, `large_file`, or `huge_file`, the disk needs a check by e2fsck `-f` before it is mounted. `dir_index` stays on a disk with `metadata_csum`. 64bit is a matter of [resize2fs(8)](resize2fs.md).

To make ext2 into ext4, back it up, and then:

```sh
tune2fs -O has_journal,extent,uninit_bg,dir_index /dev/sdb1
e2fsck -fD /dev/sdb1
```

Old files keep their lists of blocks; e2fsck `-E` bmap2extent changes them.

To count and limit what users have:

```sh
tune2fs -Q usrquota,grpquota /dev/sdb1
```

A disk that is mounted can get another name, UUID, and other settings of the superblock. A feature that needs more than that waits until the disk is unmounted. Changes in the journal of a disk that is not mounted are first copied to their places.

Without `has_journal`, `orphan_file` goes too, as the kernel does not use the one without the other. The reference leaves it, and e2fsck then finds a fault.

## Limits

These stop with an error, and leave the image as it was:

- A disk that is in use, but not by a mount, and an image file that is mounted or behind a loop device in use. The reference changes them.
- A disk with multiple mount protection (the mmp feature), or with a feature that is not known.
- `-U` on a disk whose checksums start from the UUID, which ext4 has without the `metadata_csum_seed` feature, and on one with a journal on another device.
- `-O` with another feature than those of [Features](#features), such as `metadata_csum`, encrypt, casefold, verity, `ea_inode`, `stable_inodes`, and mmp, which the reference changes.
- `-O` without `has_journal` or `orphan_file` while files that were deleted when they were open wait for their end. Run e2fsck first.
- `-O` and `-Q` that would remove a file of quota or the list of `orphan_file` when the inode that the superblock names for it is not surely that file. Run e2fsck `-f` first. The reference frees what the superblock names, which can be somebody's file.
- Any change of a disk whose journal is on another device and holds changes, but for giving that journal up with `-f` `-f`. Mount the disk once, which copies the changes to their places. The reference does that itself.
- `-J` with device=, location=, or `fast_commit_size=`, `-I`, which makes inodes larger, and the extended options `clear_mmp` and `orphan_file_size`.
- A user or group above 65535, or a stride above 65535. The superblock has no room for it, and the reference stores another number.
- A backup superblock that does not match its filesystem. The reference writes over it.

All backup superblocks are looked at before anything is written, and they are written before the first one.

## Related

[dumpe2fs(8)](dumpe2fs.md), [e2label(8)](e2label.md), [mke2fs(1)](mke2fs.md)

[Manual page](../../userland/man/pages/man8/tune2fs.8) · [All commands](README.md)
