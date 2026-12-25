<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sum.1. Do not edit it by hand. -->

# sum

Compute legacy checksums.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [5 test cases](../../userland/sum/suite).

## Usage

```
sum [OPTION]... [FILE]...
```

Print the checksum and rounded block count. A dash or no files reads standard input.

## Options

- **`-r`**\
  Rotate the BSD checksum and use 1024-byte blocks (default).

- **`-s`**, **`--sysv`**\
  Fold the byte sum and count 512-byte blocks.

[Manual page](../../userland/man/pages/man1/sum.1) · [All commands](README.md)
