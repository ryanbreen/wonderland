<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/tune2fs.8. Do not edit it by hand. -->

# tune2fs

Show or change the settings of ext2, ext3, or ext4.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [39 test cases](../../userland/tune2fs/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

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
  Set extended options: `stride=BLOCKS` and `stripe_width=BLOCKS` for RAID, `hash_alg=` legacy, `half_md4`, or tea for new directories, `mount_opts=TEXT` for mount options that the kernel adds, `mmp_update_interval=SECONDS`, `clear_mmp` to take away the mark of a host that no longer uses the disk, with `-f`, `orphan_file_size=SIZE` for the list that `-O` `orphan_file` makes, `force_fsck` to have the next check look at everything, `test_fs` and `^test_fs` to say whether experimental kernel code may mount the filesystem, `encoding=` utf8 to allow directories that ignore case, and `encoding_flags=` strict or nostrict. Of several of these lists, only the last counts, as for the reference.

- **`-f`**\
  Give up a journal on another device, which still names this filesystem. When it holds changes, these are lost, and `-f` has to be given twice, with nothing else that `-O` changes. The disk then needs a check by e2fsck `-f`. This works also when the journal is gone, where the reference and [e2fsck(8)](e2fsck.md) stop: `tune2fs -f -f -O ^has_journal /dev/sdb1`.

- **`-g GROUP`**, **`-u USER`**\
  Let the group or the user, by number or by name, use the reserved blocks.

- **`-i N[dmsw]`**\
  Have the filesystem checked after N days, months of 30 days, seconds, or weeks. Without a unit, N counts days. 0 turns that off.

- **`-I BYTES`**\
  Make every inode this large, a power of 2 up to the size of a block, which makes room for more attributes and for exact times, also on a disk with `flex_bg`. The disk must not be mounted, and inodes never become smaller. When there is no room for that, nothing is changed. When it is cut short, the disk is not mounted until [e2fsck(8)](e2fsck.md) from this package has finished it, as [resize2fs(8)](resize2fs.md) says under INTERRUPTIONS.

- **`-j`**\
  Add a journal, which makes ext2 into ext3.

- **`-J WORD[,...]`**\
  Add a journal. `size=MIB` is its size, and `fast_commit_size=KIB` that of its part for fast commits. `location=BLOCK` puts it at this block, or at a byte with a unit such as 512M. `device=NAME` uses the journal on another device, or in a file, that mke2fs `-O` `journal_dev` made. One whose superblock is of the first version is refused, as that does not say who uses it. It must be empty, have blocks of the same size, and have no other user.

- **`-L NAME`**\
  Set the volume name, of up to 16 bytes.

- **`-m PERCENT`**, **`-r BLOCKS`**\
  Reserve up to half of the filesystem.

- **`-s 0|1`**\
  With 1, say that the superblock has copies in few groups already. An old filesystem with a copy in every group stays as it is, and the exit status is 1. So does any filesystem with 0.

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
  Replace the identifier with a UUID, or with one that random, time, or clear makes. Checksums that start from the UUID are written again when the disk is not mounted, and a journal on another device is told the new one. That is refused when the journal holds changes that this disk does not know of, as it does when another disk with the same UUID uses it.

- **`-z FILE`**\
  Keep what blocks hold before they are written in the new file FILE, from which [e2undo(8)](e2undo.md) brings it back. The command for that is printed. When FILE is an empty word, the file is tune2fs-DEVICE.e2undo in the folder that `E2FSPROGS_UNDO_DIR` names, or else in `/var/lib/e2fsprogs`. FILE must not be there yet, where the original adds to an older one, and when it cannot be made, nothing is changed, where the original goes on without it.

## Features

Of a disk that is not mounted, `-O` can add and remove `dir_index`, `dir_nlink`, `extra_isize`, `fast_commit`, `has_journal`, `huge_file`, `large_file`, `metadata_csum`, `metadata_csum_seed`, mmp, `orphan_file`, project, quota, and read-only. It can add but not remove casefold, `ea_inode`, encrypt, extent, `flex_bg`, `large_dir`, `stable_inodes`, `uninit_bg`, and verity, and it can remove `resize_inode`. To ask for another change is a mistake, also where the disk is that way already. `metadata_csum` gives every part of the disk its checksum, or takes these away, after a check of the whole disk. While checksums are written, also for `-U`, the superblock says that there are none. When that is cut short, the disk is whole but has no checksums: run e2fsck `-f`, and then tune2fs `-O` `metadata_csum` again. Nothing can keep an image file from being mounted in the meantime. tune2fs looks for that again before its last write, and then stops and leaves the disk without checksums. filetype can be added and removed; with this, and without `resize_inode`, `large_file`, or `huge_file`, the disk needs a check by e2fsck `-f` before it is mounted. `dir_index` stays on a disk with `metadata_csum`. 64bit is a matter of [resize2fs(8)](resize2fs.md).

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

Breenix writes a disk as mkfs.ext4 makes it, also with `uninit_bg`. It only reads one with `ea_inode`, `fast_commit`, `large_dir`, mmp, project, quota, read-only, or verity, and one whose journal is on another device, and it does not mount one with casefold or encrypt.

A disk that is mounted can get another name, UUID, and other settings of the superblock. A feature that needs more than that waits until the disk is unmounted. Changes in the journal of a disk that is not mounted are first copied to their places.

Without `has_journal`, `orphan_file` goes too, as the kernel does not use the one without the other. The reference leaves it, and e2fsck then finds a fault.

## Limits

These stop with an error, and leave the image as it was:

- A disk that is in use, but not by a mount, and an image file that is mounted or behind a loop device in use. The reference changes them.
- A disk with a feature that is not known, and one with multiple mount protection (the mmp feature) that another host uses.
- `-U` on a disk with `ea_inode` or `stable_inodes`, where something on the disk was computed from the UUID, and on a mounted one whose checksums start from it, which ext4 has without the `metadata_csum_seed` feature.
- `-O` with another feature than those of [Features](#features).
- `-O` without `has_journal` or `orphan_file` while files that were deleted when they were open wait for their end. Run e2fsck first.
- `-O` and `-Q` that would remove a file of quota or the list of `orphan_file` when the inode that the superblock names for it is not surely that file. Run e2fsck `-f` first. The reference frees what the superblock names, which can be somebody's file.
- Any change of a disk whose journal is on another device and holds changes, when that device is not found, but for giving that journal up with `-f` `-f`.
- A user or group above 65535, or a stride above 65535. The superblock has no room for it, and the reference stores another number.
- A backup superblock that does not match its filesystem. The reference writes over it.

All backup superblocks are looked at before anything is written, and they are written before the first one.

## Related

[dumpe2fs(8)](dumpe2fs.md), [e2label(8)](e2label.md), [mke2fs(1)](mke2fs.md)

[Manual page](../../userland/man/pages/man8/tune2fs.8) · [All commands](README.md)
