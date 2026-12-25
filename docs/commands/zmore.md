<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zmore.1. Do not edit it by hand. -->

# zmore

Page compressed or plain text with more.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 7 of its [8 test cases](../../userland/zmore/suite).

## Examples

Page through two compressed files.

```sh
zmore first.gz second.Z
```

## Usage

```
zmore [--] [FILE]...
```

Expand each file and send the contents to more. A dash or no operands reads standard input. A heading identifies each file when several are given. Input errors appear in the pager. Its exit status determines the result. Use Space for the next screen, Return for a line, and q to leave.

## Options

Use `--` before a leading file name that starts with a dash. Names beginning with a plus sign are file operands. Supply pager options through PAGER.

## Environment

`PAGER` selects the pager and its whitespace-separated arguments. The default is more. No shell is invoked. The pager receives LESSOPEN set to `|gzip -cdfq -- %s`. The input stream is already expanded, so more need not run the preprocessor.

## Related

[gzip(1)](gzip.md), [more(1)](more.md), [zless(1)](zless.md)

[Manual page](../../userland/man/pages/man1/zmore.1) · [All commands](README.md)
