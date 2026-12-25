<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lzmore.1. Do not edit it by hand. -->

# lzmore

Page compressed or plain text with more.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [8 test cases](../../userland/lzmore/suite).

## Examples

Page through two compressed files.

```sh
lzmore first.lzma second.lzma
```

## Usage

```
lzmore [--] [FILE]...
```

Show each file in a pager, one after another. A heading names each file. Files in the formats xz reads are expanded, and any other file is shown as it is.

On a terminal, a prompt between files names the next one. Press s to skip it, q or e to leave, or any other key to go on.

A dash or no operands reads standard input. File names are data. No shell sees them.

## Options

Use `--` before a leading file name that starts with a dash. A first argument of `--help` or `--version` shows a summary or the version. Every other argument is a file name.

## Environment

`PAGER` selects the pager and its whitespace-separated arguments. The default is more. No shell is invoked.

## Exit status

Return 0, or 1 if data is damaged or the pager cannot run. A missing file is reported and does not change the status, as in xz 5.8.1.

## Related

[lzless(1)](lzless.md), [more(1)](more.md), [xz(1)](xz.md), [zmore(1)](zmore.md)

[Manual page](../../userland/man/pages/man1/lzmore.1) · [All commands](README.md)
