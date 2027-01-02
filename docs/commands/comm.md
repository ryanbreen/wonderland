<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/comm.1. Do not edit it by hand. -->

# comm

Separate common and unique lines of sorted files.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [14 test cases](../../userland/comm/suite).

> [!NOTE]
> **Limits:** [sort(1)](sort.md) says where the order of a language comes from on each system. Without its file, the bytes decide in every locale.
>
> Where both files are standard input, its lines are all common to both. The original reports an error at the end.

## Examples

Show the lines that two sorted files share.

```sh
comm -12 old new
```

## Usage

```
comm [OPTION]... FILE1 FILE2
```

Use the same ordering for both inputs. The three columns hold records only in FILE1, only in FILE2 and in both files.

## Options

- **`-1`**, **`-2`**, **`-3`**\
  Hide the corresponding column. Combine flags to select just one set of records.

- **`--check-order`**, **`--nocheck-order`**\
  Stop on disorder or omit order checking.

- **`--output-delimiter=TEXT`**, **`--total`**, **`-z`**\
  Change the column separator, append counts or use NUL records.

## Environment

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose order the lines must have, which is that of [sort(1)](sort.md) in the same locale. On Linux, two lines can be equal there with other bytes, and the third column then has the one of the second file.

## Related

[sort(1)](sort.md), [diff(1)](diff.md), [join(1)](join.md)

[Manual page](../../userland/man/pages/man1/comm.1) · [All commands](README.md)
