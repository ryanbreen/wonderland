<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/du.1. Do not edit it by hand. -->

# du

Measure space under files and directories.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [46 test cases](../../userland/du/suite).

> [!NOTE]
> **Limits:** The reason follows the name of a file that cannot be reached, also with `-L`. An unknown option is reported before a mistake in the value of another one. With `--inodes`, a unit in `-B` such as KB has no part in the counts.

## Examples

Show the size of each directory here, and of all together.

```sh
du -h -d 1 .
```

## Usage

```
du [OPTION]... [FILE]...
```

Walk the named trees or the current directory. Charge allocated space once per hard-linked file unless `-l` requests a count for every name. The names of a directory come in the order the file system gives them. A path can have any length, and folders can be inside each other at any depth.

## Options

- **`-a`**, **`-s`**, **`-d N`**, **`--max-depth=N`**, **`-c`**\
  Include files, show only operand totals, report through depth N or add a grand total. `-S` leaves subdirectories out of parent counts.

- **`-b`**, **`--apparent-size`**, **`--inodes`**\
  Measure lengths in bytes, lengths in display units or object counts.

- **`-h`**, **`--si`**, **`-B SIZE`**, **`-k`**, **`-m`**\
  Scale in binary or decimal units, or count in SIZE units, KiB or MiB.

- **`-D`**, **`-H`**, **`-L`**, **`-P`**\
  Follow operand links with `-D` or `-H`, all links with `-L` or none with `-P`. Use `-x` to stay on one device.

- **`--exclude=GLOB`**, **`-X FILE`**, **`-t SIZE`**\
  Skip matches of a pattern or a file of patterns. A positive threshold sets a minimum, a negative one a maximum magnitude. Its unit is one of K, M, G, T, P, and E, or k or m, in steps of 1024, also with iB after it, and with B in steps of 1000. What a range such as \[a-c] of a pattern has is up to `LC_COLLATE`, as [grep(1)](grep.md) says.

- **`--files0-from=FILE`**, **`-0`**\
  Read NUL-separated names from FILE or `-` for standard input. Use `-0` to terminate results with NUL.

- **`--time[=WORD]`**, **`--time-style=STYLE`**\
  Show the latest modification, access or change time. Styles include iso, long-iso, full-iso and +FORMAT.

## Environment

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names in the times of `--time`. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. A decimal mark in a size of `-h` is that of the locale. `--block-size='1` also puts its marks between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Related

[df(1)](df.md), [wc(1)](wc.md)

[Manual page](../../userland/man/pages/man1/du.1) · [All commands](README.md)
