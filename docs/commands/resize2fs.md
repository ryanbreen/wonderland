<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/resize2fs.8. Do not edit it by hand. -->

# resize2fs

Change the size of an ext2, ext3, or ext4 filesystem.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [11 test cases](../../userland/resize2fs/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
resize2fs [-fFpMP] [-S STRIDE] [-z UNDO] DEVICE [-b|-s|SIZE]
```

Give the filesystem on DEVICE, a block device or an image file, another size. SIZE counts filesystem blocks, or units with a suffix: s for sectors of 512 bytes, and K, M, G, and T for binary multiples of a byte. A leading 0x or 0 makes it hexadecimal or octal. Without SIZE, the filesystem gets the size of its device or image file, rounded down to a multiple of 4 KiB, as in the original. With blocks of 1 or 2 KiB, that can be up to 3 blocks less than it had. An image file is made as long as its filesystem. A device is not changed: make a partition larger before, and smaller only after this.

A last block group that would hold hardly more than its own metadata is left out, so the filesystem can become a little smaller than SIZE.

A filesystem that is mounted can grow, and the kernel does that. To shrink, it must not be mounted. One that is not mounted must have been checked since the last mount, with e2fsck `-f`. Where files have to move, resize2fs checks it once more before anything is written.

Everything is worked out first. Without room for all files at the new size, an error is shown and the filesystem stays as it was.

## Options

- **`-b`**\
  Give the filesystem block numbers of 64 bits, which it needs from 2^32 blocks. Its size stays.

- **`-s`**\
  Go back to block numbers of 32 bits, when it has fewer blocks than that. Its size stays.

- **`-f`**\
  Go on although the filesystem was not checked, or SIZE is below the estimate of the smallest one. A filesystem with errors is refused all the same, and so is one with a journal to replay.

- **`-F`**\
  Flush the buffers of the device first. An image file has none, and is refused.

- **`-M`**\
  Shrink to the estimate that `-P` shows, or as near to it as the files allow.

- **`-p`**\
  Show how far each step is.

- **`-P`**\
  Print an estimate of the smallest size, in blocks, and exit. This changes nothing.

- **`-S STRIDE`**\
  Store the stride of a RAID array, in blocks, and place the bitmaps of new groups by it.

- **`-z UNDO`**\
  Save each block that will change to a new file, for [e2undo(8)](e2undo.md). An empty word stands for resize2fs-DEVICE.e2undo in the folder that `E2FSPROGS_UNDO_DIR` names, or else in `/var/lib/e2fsprogs`. An image file keeps its new length when that is undone, and with this option it is not made shorter, because its end is part of what comes back. The original cuts it off. A mounted filesystem is refused with this option.

## Interruptions

When this is cut short, at any write, no file is lost. Run e2fsck `-fy` from this package. The filesystem then has its old size and form or its new one. Everything in the way is copied to free blocks and inodes first, and what leads to it is changed after that.

With `-b` or `-s`, and where files get other inodes, many blocks have to change together. A copy of what the filesystem will be goes to free blocks before that, and the superblock says for the time of the change where that is. Such a filesystem is not mounted, and [blkid(1)](blkid.md) does not know it. e2fsck finishes the change. A check of another package does not know of the copy, and may go by a backup of the superblock. When there is no room for the copy, nothing is changed.

## Limits

The option `-d` is refused, and so is a filesystem whose files share blocks (`shared_blocks`), until e2fsck `-E` `unshare_blocks` has given each its own. A filesystem with clusters (bigalloc) changes its size without `-f`, which the original asks for. With `-b` or `-s` it must not be mounted.

With `stable_inodes`, a file never gets another inode. A SIZE that would need that is refused before anything is written, also with `-f`, and `-M` and `-P` stop at the group with the last inode in use.

`-s` is refused, and nothing is changed, when a group has more than 65535 blocks, clusters, or inodes, which descriptors of 32 bytes cannot count.

With `flex_bg`, the estimate of `-P` is lower than that of the original, which counts metadata of groups that go away. The groups added to a filesystem that is not mounted keep their bitmaps and inodes in themselves, also with `flex_bg`.

The original goes on with a journal to replay when `-f` is given, which can lose what the journal holds.

## Exit status

0 for success, and 1 for an error.

## Related

[dumpe2fs(8)](dumpe2fs.md), [e2fsck(8)](e2fsck.md), [e2undo(8)](e2undo.md), [mke2fs(8)](mke2fs.md), [tune2fs(8)](tune2fs.md)

[Manual page](../../userland/man/pages/man8/resize2fs.8) · [All commands](README.md)
