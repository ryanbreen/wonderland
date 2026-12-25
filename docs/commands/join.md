<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/join.1. Do not edit it by hand. -->

# join

Pair sorted records with equal fields.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 39 of its [40 test cases](../../userland/join/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Join two sorted files where the second field of one is the first field of the other.

```sh
join -t, -1 2 -2 1 people cities
```

## Usage

```
join [OPTION]... FILE1 FILE2
```

Sort both files on their join fields first. The default key is field one. When a key occurs several times on both sides, write every matching pair.

## Options

- **`-1 N`**, **`-2 N`**, **`-j N`**\
  Select the key for the first file, the second file, or both. The old forms `-j1` N and `-j2` N select it for one file.

- **`-t CHAR`**, **`-i`**, **`-z`**\
  Choose a field separator, fold key case, or use NUL records. An empty CHAR makes each row one field. Only ASCII letters have two cases for `-i`, as in the original.

- **`-a SIDE`**, **`-v SIDE`**\
  Include unmatched rows from side 1 or 2, or show just the unmatched rows.

- **`-o LIST`**, **`-e TEXT`**\
  Select the key with 0 and fields with 1.N or 2.N. Use auto for fixed columns and `-e` to fill absent values. A comma, a space, or a tab separates the fields of a list. In the old form, more operands follow `-o`, each a list: those that are more than the two files.

- **`--header`**, **`--check-order`**, **`--nocheck-order`**\
  Join the first rows as headings, require sorted input or disable order checks.

## Limits

[sort(1)](sort.md) says where the order of a language comes from on each system. Without its file, the bytes decide in every locale.

With `--check-order`, the original writes nothing of a key if the line after its last one is out of order. Where the lines of the first file with that key take more than a megabyte, a part of them is written before that error here. All lines of the second file with one key are in memory at a time.

Without `-t`, each blank of the locale ends a field: a space, a tab, and in UTF-8 others such as an em space, but not a no-break space.

## Environment

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose order the join fields must have, which is that of [sort(1)](sort.md) in the same locale. Fields that are equal there match, on Linux also with other bytes. With `-i`, the fields must be in the order of their bytes in capital letters, and `LC_CTYPE` says which letters have one. In a locale with UTF-8 only those of ASCII do.

## Related

[sort(1)](sort.md), [paste(1)](paste.md), [comm(1)](comm.md)

[Manual page](../../userland/man/pages/man1/join.1) · [All commands](README.md)
