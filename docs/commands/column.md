<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/column.1. Do not edit it by hand. -->

# column

Arrange text in columns or aligned tables.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [32 test cases](../../userland/column/suite).

> [!NOTE]
> **What's missing:** Trees, the properties of columns, wrapping and cutting, and `-m`.
>
> **Limits:** `-C`, `-E`, `-m`, `-T`, and `-W`, which describe, trim, and wrap columns, and the tree options `-i`, `-p`, and `-r` are refused.

## Examples

Line up a file with commas as a table, and name its columns.

```sh
column -t -s, -N item,count data
```

## Usage

```
column [OPTION]... [FILE]...
```

Fill a grid downwards by default. In table mode split each row into fields and align corresponding fields across rows.

## Options

- **`-c N`**, **`-x`**, **`-S N`**\
  Set grid width, fill across rows first, or put at least N spaces between cells instead of tabs.

- **`-t`**, **`-s CHARS`**, **`--separator=CHARS`**, **`-o TEXT`**\
  Build a table. Choose input separator characters and the string between output fields.

- **`-N LIST`**, **`-d`**, **`-J`**, **`-n NAME`**\
  Name columns, hide headings, request JSON, or name the JSON table. Empty names in a list are left out.

- **`-R LIST`**, **`-H LIST`**, **`-O LIST`**\
  Right align, hide, or move selected columns to the front. A list holds names, numbers from 1, and numbers from the last column, such as `-1`. For `-R` and `-H` it also holds ranges such as 2-4 and a dash for the columns without a name, and 0 alone means every column.

- **`-l N`**, **`-L`**\
  Keep remaining text together in field N or preserve empty lines. The accepted `-e` switch has no effect.

## Related

[paste(1)](paste.md)

[Manual page](../../userland/man/pages/man1/column.1) · [All commands](README.md)
