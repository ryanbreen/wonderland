<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zstdless.1. Do not edit it by hand. -->

# zstdless

Page Zstandard streams through less.

Compared with **Zstandard 1.5.7**, the version in Debian 13, in all of its [31 test cases](../../userland/zstdless/suite).

## Usage

```
zstdless [ option ... ] [ -- ] [ file ... ]
```

Run less with each file, decoded by zstd as less opens it. Files made by gzip, xz, lzma, and lz4 are decoded too, and one file can join parts in several of the formats. Data that is not compressed passes through unchanged. With no names, read standard input. Pass pager flags before the names. For example, `-S` clips long lines. [less(1)](less.md) describes them all. A command such as +G or +F runs when the first file opens. Use two dashes to protect a file name beginning with a dash.

A file that cannot be read is reported by zstd and then by less, which moves on to the next file. The exit status is that of less.

## Environment

zstdless sets LESSOPEN for less, replacing any value in the environment.

## Related

[less(1)](less.md), [zstd(1)](zstd.md), [zstdcat(1)](zstdcat.md)

[Manual page](../../userland/man/pages/man1/zstdless.1) · [All commands](README.md)
