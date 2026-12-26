<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/wc.1. Do not edit it by hand. -->

# wc

Count lines, words, characters and bytes.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [23 test cases](../../userland/wc/suite).

## Examples

Count the lines, the words, and the characters of a file.

```sh
wc -lwm notes
```

## Usage

```
wc [OPTION]... [FILE]...
```

Read files or standard input. With no selectors print newline, word and byte counts. A final line without a newline adds no newline to the count. When reading fails, what was read before the failure is counted and shown, and the exit status is 1.

## Options

- **`-l`**, **`-w`**, **`-c`**, **`-m`**, **`-L`**\
  Select newlines, words, bytes, characters or the greatest display width of any line.

- **`--files0-from=FILE`**\
  Take NUL-delimited input names from FILE.

- **`--total=WHEN`**, **`--debug`**\
  Use auto, always, only or never for the totals row, or the start of one of these words. `--debug` reports how counts are computed.

## Related

[du(1)](du.md)

[Manual page](../../userland/man/pages/man1/wc.1) · [All commands](README.md)
