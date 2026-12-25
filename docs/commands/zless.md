<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zless.1. Do not edit it by hand. -->

# zless

Browse compressed text with less.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 25 of its [26 test cases](../../userland/zless/suite).

## Examples

Read a compressed file a screen at a time, with line numbers.

```sh
zless -N history.gz
```

## Usage

```
zless [LESS-OPTION]... [FILE]...
```

Run less with a gzip preprocessor for each named file and for standard input. Plain files pass through unchanged. Use Space to advance, b to turn back a page, / to search, and q to leave.

A dash, or no file names with input from a pipe or a file, reads standard input.

## Options

Options go to less. For example, `-N` shows line numbers and `-F` exits if the text fits on one screen. [less(1)](less.md) describes them all. A command such as +G or +F runs when the first file opens. Use `--` before names beginning with a dash.

## Environment

Set LESSOPEN to `|-gzip -cdfq -- %s`  and LESSMETACHARS to the zless quoting set for the pager.

## Related

[gzip(1)](gzip.md), [less(1)](less.md), [zcat(1)](zcat.md), [zmore(1)](zmore.md)

[Manual page](../../userland/man/pages/man1/zless.1) · [All commands](README.md)
