<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zstdcat.1. Do not edit it by hand. -->

# zstdcat

Decode Zstandard files to standard output.

Compared with **Zstandard 1.5.7**, the version in Debian 13, in all of its [17 test cases](../../userland/zstdcat/suite).

## Usage

```
zstdcat [ -qtl ] [ -o output ] [ file ... ]
```

Decode each file in turn, as zstd `-dcf` does, and keep the files. A dash or an empty list of names reads standard input. Files made by gzip, xz, lzma, and lz4 are decoded too, and one file can join parts in several of the formats. Other data is copied as it is, also behind a compressed part.

## Options

Options are those of [zstd(1)](zstd.md). These are the usual ones:

- **`--no-pass-through`**\
  Refuse data that is not compressed.

- **`-o file`**\
  Write to this file.

- **`-t`**, **`-l`**\
  Check the files, or describe them.

- **`-r`**, **`--filelist file`**\
  Descend into directories, or read names from a file.

- **`-D file`**, **`--patch-from=file`**\
  Use the dictionary, or the older version, that the file was compressed with.

- **`--long=N`**, **`-MN`**\
  Allow windows of 2^N bytes, or memory up to N.

- **`--no-check`**\
  Don't verify checksums.

- **`-q`**\
  Show errors only. Given twice, show nothing.

## Related

[zstd(1)](zstd.md), [unzstd(1)](unzstd.md)

[Manual page](../../userland/man/pages/man1/zstdcat.1) · [All commands](README.md)
