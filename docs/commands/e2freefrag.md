<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/e2freefrag.8. Do not edit it by hand. -->

# e2freefrag

Measure the free block runs of ext2, ext3, or ext4.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [9 test cases](../../userland/e2freefrag/suite).

## Usage

```
e2freefrag [-c KIB] IMAGE
```

Read the block allocation bitmaps and summarize contiguous free runs by size. Each histogram row gives the number of runs, the number of blocks they cover, and their share of free space.

`-c` KIB also counts completely free aligned chunks. Choose a power of two at least as large as the filesystem block in KiB. Use `-h` for usage.

Where the filesystem has checksums over its bitmaps, a wrong one is an error. A bitmap at block 0, or outside its group in a filesystem without `flex_bg`, is an error too. The original takes all of such a group for free. With bigalloc, whose bitmaps count clusters of blocks, the runs are measured in full. The original finds none there.

## Related

[dumpe2fs(8)](dumpe2fs.md)

[Manual page](../../userland/man/pages/man8/e2freefrag.8) · [All commands](README.md)
