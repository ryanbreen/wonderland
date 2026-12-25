<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lzless.1. Do not edit it by hand. -->

# lzless

Browse xz or lzma compressed text with less.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [9 test cases](../../userland/lzless/suite).

## Examples

Read a compressed file a screen at a time, with line numbers.

```sh
lzless -N history.lzma
```

## Usage

```
lzless [LESS-OPTION]... [FILE]...
```

Run less with xz as the preprocessor for each file and for standard input. Plain files pass through unchanged. Use Space to advance, b to turn back a page, / to search, and q to leave.

## Options

Options go to less. For example, `-N` shows line numbers and `-F` exits if the text fits on one screen. Use `--` before names beginning with a dash. A first argument of `--help` or `--version` describes lzless itself.

## Environment

`LESSOPEN` is always set to `||-xz --format=auto -cdfqQ -- %s`. `LESSMETACHARS` is set to the characters special to the shell unless it already has a value. less quotes them in file names.

## Exit status

The status is that of less. Damaged data is reported by xz on standard error.

## Related

[less(1)](less.md), [lzmore(1)](lzmore.md), [xz(1)](xz.md), [zless(1)](zless.md)

[Manual page](../../userland/man/pages/man1/lzless.1) · [All commands](README.md)
