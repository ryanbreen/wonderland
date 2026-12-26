<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fold.1. Do not edit it by hand. -->

# fold

Wrap long input lines at a width.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [13 test cases](../../userland/fold/suite).

> [!NOTE]
> **Limits:** In every locale fold counts the columns that UTF-8 text takes on a terminal, or characters with `-c`, and divides a character only with `-b`, which counts bytes. The fold of GNU Coreutils 9.7 has no `-c` and always counts each byte as a column, so it breaks lines with accented or East Asian text earlier, sometimes inside a character.

## Examples

Break long lines between words, at 60 columns.

```sh
fold -s -w 60 notes
```

## Usage

```
fold [-bcs] [-w N] [FILE]...
```

Insert newlines where the next text would pass the right edge. The default width is 80 display columns, so byte lengths can vary.

## Options

- **`-w N`**, **`-b`**, **`-c`**\
  Change the width or measure in bytes or characters.

- **`-s`**\
  Prefer breaking after a blank when one fits.

## Related

[column(1)](column.md)

[Manual page](../../userland/man/pages/man1/fold.1) · [All commands](README.md)
