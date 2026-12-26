<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unzstd.1. Do not edit it by hand. -->

# unzstd

Restore files compressed with Zstandard.

Compared with **Zstandard 1.5.7**, the version in Debian 13, in all of its [27 test cases](../../userland/unzstd/suite).

## Usage

```
unzstd [ -cfktlqrv ] [ -o output ] [ file ... ]
```

Restore each file, as zstd `-d` does. Remove `.zst` from its name, and turn `.tzst` into `.tar`. Files with the suffixes `.gz`, `.tgz`, `.xz`, `.txz`, `.lzma`, `.lz4`, and `.tlz4` are restored too, and one file can join parts in several of the formats. With no file names, decode standard input.

## Options

Options are those of [zstd(1)](zstd.md). These are the usual ones:

- **`-c`**\
  Write to standard output.

- **`-o file`**\
  Write to this file. The results of several inputs follow each other in it.

- **`-t`**, **`-l`**\
  Check the files, or describe them, and write nothing.

- **`-f`**\
  Replace existing files.

- **`--rm`**\
  Remove each input after its result is complete. An input that is damaged stays.

- **`--output-dir-flat dir`**, **`--output-dir-mirror dir`**\
  Write the results into a directory, or into a copy of the input's tree there.

- **`-D file`**, **`--patch-from=file`**\
  Use the dictionary, or the older version, that the file was compressed with.

- **`--long=N`**, **`-MN`**\
  Allow windows of 2^N bytes, or memory up to N.

- **`--no-check`**\
  Don't verify checksums.

- **`-q`**\
  Show errors only. Given twice, show nothing.

## Related

[zstd(1)](zstd.md), [zstdcat(1)](zstdcat.md)

[Manual page](../../userland/man/pages/man1/unzstd.1) · [All commands](README.md)
