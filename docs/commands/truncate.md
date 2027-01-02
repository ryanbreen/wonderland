<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/truncate.1. Do not edit it by hand. -->

# truncate

Shrink or extend files to a specified length.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [18 test cases](../../userland/truncate/suite).

## Examples

Make a file 1 MiB larger.

```sh
truncate -s +1M scratch
```

## Usage

```
truncate [OPTION]... FILE...
```

Shrinking discards trailing bytes. Newly extended space reads as zeros. Missing files are created unless `-c` is given.

## Options

- **`-s SIZE`**, **`--size=SIZE`**\
  Use a byte count or a scaled length: K, M, G, T, P, E, Z, Y, R, and Q are powers of 1024, KB, MB, and so on are powers of 1000, and KiB, MiB, and so on are the same as K and M. K, M, G, and T can be small letters. A letter alone is one of its unit. Prefix + or `-` to adjust, \< or > to impose an upper or lower bound, / or % to round down or up to a multiple. Two of them, such as \<+1, are refused. With more than one `-s`, the last number counts, and an operation of an earlier one stays unless the last one has its own. A minus becomes a plus then, so `-s` `-2` `-s` 9 adds nine bytes. Quote shell operators.

- **`-r FILE`**, **`-o`**\
  Use a reference length as the starting point or interpret counts in I/O blocks. The reference is a file, and not a folder.

## Related

[dd(1)](dd.md), [stat(1)](stat.md)

[Manual page](../../userland/man/pages/man1/truncate.1) · [All commands](README.md)
