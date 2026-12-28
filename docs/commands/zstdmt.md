<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zstdmt.1. Do not edit it by hand. -->

# zstdmt

Compress with Zstandard on every core.

Compared with **Zstandard 1.5.7**, the version in Debian 13, in all of its [11 test cases](../../userland/zstdmt/suite).

## Usage

```
zstdmt [ -dtlcfkqrv ] [ -LEVEL ] [ -o output ] [ file ... ]
```

Compress each file to a file with `.zst` behind its name, as zstd does, in one thread for each core. Options are those of [zstd(1)](zstd.md). Use `-T` to choose another number of threads, and `-B` for the size of the piece that each one takes. Restoring with `-d` takes one thread, and a second one to write, once the result is more than 1 MiB and writing takes time. In a large file a third one reads ahead: see `--single-thread` in [zstd(1)](zstd.md).

## Environment

`ZSTD_CLEVEL` supplies a default level.

## Related

[zstd(1)](zstd.md), [unzstd(1)](unzstd.md), [zstdcat(1)](zstdcat.md)

[Manual page](../../userland/man/pages/man1/zstdmt.1) · [All commands](README.md)
