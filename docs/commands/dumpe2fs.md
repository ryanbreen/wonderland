<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/dumpe2fs.8. Do not edit it by hand. -->

# dumpe2fs

Show the metadata and free ranges of ext2, ext3, and ext4.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in 19 of its [20 test cases](../../userland/dumpe2fs/suite).

> [!NOTE]
> **Limits:** The journal is described, and not replayed: what it still holds is not in the report, as with the original.

## Usage

```
dumpe2fs [-b | -h | -g | -m] [-fix] [-o superblock=BLOCK] [-o blocksize=BYTES]
         IMAGE
```

Without options, print the superblock followed by each block group's metadata locations, counters, and free ranges. IMAGE is a file, a device, or a device named as `LABEL=NAME` or `UUID=IDENTIFIER`.

## Options

- **`-b`**\
  Print only the blocks that inode 1 lists as damaged on the device.

- **`-f`**\
  Show what can be read of a filesystem with a feature that is not known here, which is refused otherwise.

- **`-g`**\
  Print a colon-delimited table of where each group keeps its metadata.

- **`-h`**\
  Print just the header.

- **`-i`**\
  Read IMAGE as a file that [e2image(8)](e2image.md) wrote without `-r` or `-Q`. What such a file does not hold, such as the journal, is left out.

- **`-m`**\
  Tell whether another host uses a filesystem with multiple mount protection (the mmp feature). This waits for as long as that host may take to renew its mark. The status is 0 if the filesystem is safe to mount, and 1 if it is in use. With `-i`, show the block with the mark instead.

- **`-o superblock=BLOCK`**\
  Read the copy of the superblock, and of the descriptors behind it, at this block. What the first ones say counts for nothing then. The first copy is at block 8193 with blocks of 1 KiB, and at 32768 with those of 4 KiB.

- **`-o blocksize=BYTES`**\
  Take this for the size of a block. Without it, a copy is sought with all sizes.

- **`-x`**\
  Show block and inode addresses in hexadecimal.

The input is opened for reading, and a mounted filesystem may change during inspection. An external journal shows its own superblock.

Where the filesystem has metadata checksums, they are checked. A superblock with a wrong one is still shown, with an error and an exit status other than 0. A group whose bitmap is damaged shows no free ranges, and is an error too. So is one whose bitmap lies at block 0, or outside the group in a filesystem without `flex_bg`. The original shows all of such a group as free. The descriptors at a copy of the superblock can be older than the bitmaps, so `-o` shows the free ranges and reports the checksum as well.

When inode 1 is damaged, `-b` reports it, and the exit status is 1. The original can show nothing, with status 0. On a terminal, control characters in labels and other text of the image are spelled out.

## Related

[debugfs(8)](debugfs.md), [e2freefrag(8)](e2freefrag.md), [e2image(8)](e2image.md), [tune2fs(8)](tune2fs.md)

[Manual page](../../userland/man/pages/man8/dumpe2fs.8) · [All commands](README.md)
