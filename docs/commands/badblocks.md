<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/badblocks.8. Do not edit it by hand. -->

# badblocks

Find unreadable blocks and check patterns in disk images.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [4 test cases](../../userland/badblocks/suite).

## Usage

```
badblocks [OPTIONS] FILE [LAST [FIRST]]
```

By default, read each complete block of FILE and print the numbers of failed blocks, one per line. Numbering starts at zero. LAST and FIRST both belong to the test range. A block list is meaningful only at the block size used when creating it.

## Options

- **`-b BYTES`**\
  Set the block size to a multiple of 512. The default is 1024.

- **`-c COUNT`**\
  Work on up to COUNT adjacent blocks together. The default is 64. Each batch must fit in 16 MiB.

- **`-i LIST`**\
  Skip block numbers from LIST. Use a dash to supply them on standard input.

- **`-o LIST`**\
  Write new block numbers to this regular file. It must be distinct from FILE.

- **`-e LIMIT`**\
  End the scan after reporting LIMIT new failures. Zero removes the limit.

- **`-p COUNT`**\
  Continue until COUNT consecutive scans find no new failures. The default is a single scan.

- **`-s`**\
  Show progress on standard error.

- **`-v`**\
  Summarize read failures, write failures, and mismatched data.

- **`-t PATTERN`**\
  Compare each block against a repeating decimal or hexadecimal value. Write modes also accept random and allow multiple patterns, one per pass.

- **`-S SEED`**\
  Start random test data from SEED. The default comes from the clock.

- **`-n`**\
  Save the original data in memory, write a pattern, check it, and restore the saved bytes. Without a pattern, use random data.

- **`-w`**\
  Erase the selected blocks by writing and verifying patterns. With no pattern arguments, use the bytes aa, 55, ff, and 00 in hexadecimal order.

- **`-B`**\
  Use buffered access, which is already the default.

## Safety

FILE may be a block device or an image file. Use either write mode only with a backup. Both refuse a device that is mounted or in use. A crash or a failed restore can lose data even with `-n`. The flag `-f` does not override that check, and `-X` does so only for a program that has the device open for writing as the standard input of badblocks, as e2fsck has it. Nonzero read delays (`-d`) are unavailable.

## Related

[e2fsck(8)](e2fsck.md), [mke2fs(8)](mke2fs.md)

[Manual page](../../userland/man/pages/man8/badblocks.8) · [All commands](README.md)
