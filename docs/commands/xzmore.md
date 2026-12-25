<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/xzmore.1. Do not edit it by hand. -->

# xzmore

Page compressed or plain text with more.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [9 test cases](../../userland/xzmore/suite).

## Examples

Page through two compressed files.

```sh
xzmore first.xz second.xz
```

## Usage

```
xzmore [--] [FILE]...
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

[more(1)](more.md), [xz(1)](xz.md), [xzless(1)](xzless.md), [zmore(1)](zmore.md)

[Manual page](../../userland/man/pages/man1/xzmore.1) · [All commands](README.md)
