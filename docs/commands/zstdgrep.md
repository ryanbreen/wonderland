<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zstdgrep.1. Do not edit it by hand. -->

# zstdgrep

Search the decoded contents of Zstandard files.

Compared with **Zstandard 1.5.7**, the version in Debian 13, in all of its [33 test cases](../../userland/zstdgrep/suite).

## Usage

```
zstdgrep [ grep-option ... ] pattern [ file ... ]
```

Feed each decoded stream to grep. With no files, read standard input. Files made by gzip, xz, lzma, and lz4 are decoded too, and one file can join parts in several of the formats. Other data is searched as it is. Use `-F` for fixed strings, `-i` for case folding, `-n` for line numbers, `-c` for counts, or `-q` to test for a match. Supply patterns with `-e` or `-f` when they would be ambiguous as operands. The other options work as [grep(1)](grep.md) describes. NUL modes are available with `-z` and `-Z`. The options that choose files and directories, such as `-r` and `--include`, are accepted, but only the named files are searched.

## Exit status

Zero means that every file has a match. One means that at least one file has none, or that no pattern was given. A decoding or search failure gives two, where the original hides damaged data behind the result of the search, and so does an option that zstdgrep cannot use, or a list of patterns that it cannot read.

A file that does not exist, or a directory, is not such a failure. zstdgrep reports it on standard error and counts it as a file without a match, so the status is one, even when another file has a match. To tell a missing file from an ordinary miss, check that the file exists first.

## Related

[grep(1)](grep.md), [zstdcat(1)](zstdcat.md)

[Manual page](../../userland/man/pages/man1/zstdgrep.1) · [All commands](README.md)
