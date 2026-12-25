<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dos2unix.1. Do not edit it by hand. -->

# dos2unix

Convert CRLF endings to newlines.

Compared with **dos2unix 7.5.2**, the version in Debian 13, in all of its [10 test cases](../../userland/dos2unix/suite).

> [!NOTE]
> **What's missing:** UTF-16, except on standard input. Code pages, and the report of `-i`.

## Examples

Write a copy with the line ends of Unix, and leave the original alone.

```sh
dos2unix -n report.txt report.lf
```

## Usage

```
dos2unix [OPTION]... [FILE]...
```

Turn carriage return and line feed pairs into single line feeds. With no files act as a filter. Named files are changed in place by default. A UTF-8 byte order mark is normally removed.

## Options

- **`-n`**, **`-o`**\
  With `-n` supply input and output names in pairs. With `-o` replace each named input.

- **`-k`**, **`-q`**\
  Keep file dates or silence routine messages.

- **`-f`**, **`-s`**\
  Force conversion of files containing binary bytes or restore the usual check that skips such files.

- **`-b`**, **`-r`**, **`-m`**\
  Retain, remove or add a UTF-8 byte order mark.

- **`-l`**, **`-e`**\
  Add a second line break at converted endings or complete a final unterminated line.

## Related

[unix2dos(1)](unix2dos.md)

[Manual page](../../userland/man/pages/man1/dos2unix.1) · [All commands](README.md)
