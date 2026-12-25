<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/tune2fs.8. Do not edit it by hand. -->

# tune2fs

Show or change the settings of ext2, ext3, or ext4.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in 25 of its [26 test cases](../../userland/tune2fs/suite).

> [!NOTE]
> **What's missing:** Adding or removing features and journals, and changing a mounted disk. [Limits](#limits) has more.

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

- **`-g GROUP`**, **`-u USER`**\
  Let the group or the user, by number or by name, use the reserved blocks.

- **`-i N[dmsw]`**\
  Have the filesystem checked after N days, months of 30 days, seconds, or weeks. Without a unit, N counts days. 0 turns that off.

- **`-L NAME`**\
  Set the volume name, of up to 16 bytes.

- **`-m PERCENT`**, **`-r BLOCKS`**\
  Reserve up to half of the filesystem.

- **`-M DIRECTORY`**\
  Record where the filesystem was last mounted.

- **`-o [^]OPTION[,...]`**\
  Add default mount options, or remove them after a caret: debug, bsdgroups, `user_xattr`, acl, uid16, `journal_data`, `journal_data_ordered`, `journal_data_writeback`, nobarrier, `block_validity`, discard, and nodelalloc. Of the three for the journal, one replaces another. This option may be given once.

- **`-T TIME`**\
  Record the time of the last check: now, or YYYYMMDD\[hh\[mm\[ss]]].

- **`-U UUID`**\
  Replace the identifier with a UUID, or with one that random, time, or clear makes.

- **`-z FILE`**\
  Keep what blocks hold before they are written in the new file FILE, from which [e2undo(8)](e2undo.md) brings it back. The command for that is printed. When FILE is an empty word, the file is tune2fs-DEVICE.e2undo in the folder that `E2FSPROGS_UNDO_DIR` names, or else in `/var/lib/e2fsprogs`. FILE must not be there yet, where the original adds to an older one, and when it cannot be made, nothing is changed, where the original goes on without it.

## Limits

These stop with an error, and leave the image as it was:

- A disk that is mounted or in use. The reference changes it.
- A disk whose journal needs to be replayed. The reference replays it. Mount the disk and unmount it first.
- A disk with multiple mount protection (the mmp feature), or with a feature that is not known.
- `-U` on a disk whose checksums start from the UUID, which ext4 has without the `metadata_csum_seed` feature, and on one with a journal on another device.
- `-O`, `-j`, `-J`, `-Q`, and `-I`, which add or remove features or make inodes larger, `-f`, and the extended options `clear_mmp` and `orphan_file_size`.
- A user or group above 65535, or a stride above 65535. The superblock has no room for it, and the reference stores another number.
- A backup superblock that does not match its filesystem. The reference writes over it.

The backup superblocks are written before the first one.

## Related

[dumpe2fs(8)](dumpe2fs.md), [e2label(8)](e2label.md), [mke2fs(1)](mke2fs.md)

[Manual page](../../userland/man/pages/man8/tune2fs.8) · [All commands](README.md)
