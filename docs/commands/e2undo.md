<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/e2undo.8. Do not edit it by hand. -->

# e2undo

Replay saved filesystem blocks in an image or on a device.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [4 test cases](../../userland/e2undo/suite).

> [!NOTE]
> **Limits:** A log that the original added to after a first use can have two records of one block. It is refused. So is one with a feature that is not known.

## Usage

```
e2undo [-fhnv] [-o OFFSET] [-z LOG] UNDO IMAGE
```

Bring back the blocks that debugfs, e2fsck, mke2fs, resize2fs, or tune2fs wrote over, from the log that they made with `-z`. Verify its checksums, record boundaries, and target superblock before writing. Then replay in ascending target order, but write the superblock last. Until then the volume has a mark that has the next e2fsck check everything, so that a replay that is cut short leaves nothing that passes for clean. Run it again to finish it, which also takes the mark away. With `-f`, on a volume whose superblock does not match the log, the mark stays for e2fsck. A log whose tool was cut short is told, and leaves a mark that has the next e2fsck check everything. It may need `-f`, because the superblock can be from any point of that run. Keep the original image safe until the restored copy has been checked. A log is intended for one image and one point in time.

## Options

- **`-n`**\
  Validate without writing.

- **`-v`**\
  Print the size and location of each replayed region.

- **`-o OFFSET`**\
  Locate the filesystem at this byte offset in IMAGE. Without this, the log says where it is.

- **`-f`**\
  Allow a superblock mismatch, also when the copy in the log is damaged. A wrong target can lose data.

- **`-z LOG`**\
  Record replaced blocks, and the superblock, in a new log for reversing this replay. An empty word stands for e2undo-IMAGE.e2undo in the folder that `E2FSPROGS_UNDO_DIR` names, or else in `/var/lib/e2fsprogs`.

- **`-h`**\
  Show the header of UNDO, without a change to IMAGE. Without operands, print usage.

## Related

[debugfs(8)](debugfs.md), [resize2fs(8)](resize2fs.md)

[Manual page](../../userland/man/pages/man8/e2undo.8) · [All commands](README.md)
