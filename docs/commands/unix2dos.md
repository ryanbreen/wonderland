<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unix2dos.1. Do not edit it by hand. -->

# unix2dos

Convert newlines to CRLF endings.

Compared with **dos2unix 7.5.2**, the version in Debian 13, in all of its [10 test cases](../../userland/unix2dos/suite).

> [!NOTE]
> **What's missing:** UTF-16, except on standard input. Code pages, and the report of `-i`.

## Examples

Write a copy with the line ends of Windows, and leave the original alone.

```sh
unix2dos -n report.lf report.txt
```

## Usage

```
unix2dos [OPTION]... [FILE]...
```

Insert a carriage return before bare line feeds. Existing CRLF pairs stay paired. With no paths filter standard input. Named files are replaced by default and an existing UTF-8 byte order mark is retained.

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

[dos2unix(1)](dos2unix.md)

[Manual page](../../userland/man/pages/man1/unix2dos.1) · [All commands](README.md)
