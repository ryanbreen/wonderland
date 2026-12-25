<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fincore.1. Do not edit it by hand. -->

# fincore

Report how many pages of each file are in memory.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [3 test cases](../../userland/fincore/suite).

## Usage

```
fincore [OPTION]... FILE...
```

Query file mappings with mincore. RES includes the entire final resident page, even if the file ends partway through it. SIZE is the logical file size. Residency can change while the command is running.

## Options

- **`-b`**, **`--bytes`**\
  Print exact byte counts.

- **`-n`**, **`--noheadings`**\
  Leave out column names.

- **`-o`**, **`--output LIST`**\
  Select RES, PAGES, SIZE, or FILE in comma-separated order.

- **`-r`**, **`--raw`**\
  Separate values with one space.

[Manual page](../../userland/man/pages/man1/fincore.1) · [All commands](README.md)
