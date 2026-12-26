<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/badblocks.8. Do not edit it by hand. -->

# badblocks

Find the blocks of a disk that do not keep their data.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [14 test cases](../../userland/badblocks/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Safety](#safety) · [Exit status](#exit-status) · [Related](#related)

## Examples

```sh
badblocks -sv /dev/sdb
badblocks -nsv -b 4096 -o bad.txt /dev/sdb
badblocks -wsv -t random -b 4096 /dev/sdb
```

Read a whole disk, test it and keep its data, and erase and test it.

## Usage

```
badblocks [OPTIONS] DEVICE [LAST [FIRST]]
```

Test each block of DEVICE, which may also be an image file, and print the numbers of those that fail, one per line. Blocks count from zero, and the test includes both LAST and FIRST. Without them it covers the whole device. A list of blocks has a meaning only for the block size that it was made with.

By default, blocks are only read. A write test finds more, and it is the one that shows a disk that claims to be larger than it is.

Transfers go past the page cache where the system allows that, so a comparison is with what the disk holds. A run of blocks that fails is tried again block by block.

## Options

- **`-n`**\
  Test by writing, and keep the data: save a run of blocks, write a pattern, read it back, compare, and write the saved data again. Signals wait until the data is back. Without `-t`, the pattern is random.

- **`-w`**\
  Test by writing, and `erase` the blocks. Each pattern is written to all blocks before any is read back and compared. Without `-t`, the patterns are aa, 55, ff, and 00 in hexadecimal.

- **`-t PATTERN`**\
  The value that fills the blocks, as a number of at most 32 bits, or the word random. A read test takes one number, and compares the blocks with it. The write tests take several of these options, and use the patterns in turn.

- **`-b BYTES`**\
  The size of a block, a power of two from 512 to 16777216. The default is 1024.

- **`-c COUNT`**\
  How many blocks to test at once. The default is 64. More than 16 MiB are tested in several steps.

- **`-i LIST`**\
  Leave out the blocks that the file LIST names, for example from an earlier run. A dash stands for standard input.

- **`-o LIST`**\
  Write the numbers of the bad blocks to the file LIST, and not to standard output. LIST cannot be a disk, the image that is tested, or an image file behind any loop device. When the system does not tell whether a file that holds something is one, it is refused too: name a new file.

- **`-e COUNT`**\
  End a pass after COUNT bad blocks. Zero, the default, is no limit. With a pattern, a pass ends only after the whole transfer in which the last of them was, so the list can be longer.

- **`-p COUNT`**\
  Repeat the test until COUNT passes in a row have found nothing new. The default is one pass.

- **`-d PERCENT`**\
  After each read, wait for this share of the time that the read took. It gives a disk that overheats some rest.

- **`-S SEED`**\
  Where random data begins, to repeat a test. The default comes from the clock.

- **`-s`**\
  Show how far the test is, once a second.

- **`-v`**\
  Say what is tested, and count the bad blocks and the errors: reads that failed, writes that failed, and blocks that held other data. Twice, it implies `-s`.

- **`-B`**\
  Go through the page cache. What was written still goes to the disk and leaves the cache before it is read back.

- **`-f`**\
  Write to a device although it is mounted or in use. This can destroy the file system on it.

- **`-X`**\
  For a program that runs badblocks while it holds the device itself, as [e2fsck(8)](e2fsck.md) does. It has the device open for writing as the standard input of badblocks.

Numbers are decimal, octal after 0, or hexadecimal after 0x.

## Limits

e2fsprogs differs from this program in these points:

- Its `-w` makes an image longer when LAST is past the end, and its `-o` accepts the image that is tested, also behind its loop device, and empties it.
- It refuses a device with more than 4294967295 blocks, and such numbers in a list for `-i`. Here both have 64 bits.
- It takes a negative number for a very large one, and an empty LAST for zero. Both are errors here.
- On a disk that fails, it also lists blocks beside the bad ones. With errors in the blocks 1000 to 1003, it lists 992 to 1007, and this program those four.
- It passes over the whole LIST of `-i` when that names block 0.
- It has no `-S`.

## Safety

Keep a backup before a write test. Even with `-n`, a loss of power, or a disk that fails, can cost data. The numbers of blocks whose data could not be put back go to standard error. Both write tests refuse a device that is mounted, swapped on, or in use by another program, and an image behind a loop device, unless `-f` is given. A block past the end of the device is a bad block, and a test never makes an image longer.

## Exit status

- **`0`**\
  The test ran, whether or not it found bad blocks.

- **`1`**\
  An argument was wrong, the device was in use or could not be opened, data could not be put back on blocks that passed the test, or the system could not write all of a pattern to the disk, so that the list, which is still printed, may lack bad blocks.

## Related

[e2fsck(8)](e2fsck.md), [mke2fs(8)](mke2fs.md)

[Manual page](../../userland/man/pages/man8/badblocks.8) · [All commands](README.md)
