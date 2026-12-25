<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bzless.1. Do not edit it by hand. -->

# bzless

Page bzip2 compressed or plain text with less.

Compared with **bzip2 1.0.8**, the version in Debian 13, in all of its [8 test cases](../../userland/bzless/suite).

## Examples

Read two compressed files, a screen at a time.

```sh
bzless first.bz2 second.bz2
```

## Usage

```
bzless [--] [FILE]...
```

Show each file in less, one after another. A heading names each file. Plain files are shown as they are. If a file does not exist, look for the same name with `.bz2` added.

Between files a prompt names the next one. Press s to skip it, q or e to leave, or any other key to go on.

A dash or no operands reads standard input. If standard output is not a terminal, copy the expanded text there as bzcat does, with the headings and prompts but without waiting for a key.

## Options

Use `--` before a leading file name that starts with a dash. A first argument of `--help` or `--version` shows a summary or the version. Every other argument is a file name.

## Exit status

Return 0, or 1 if data is damaged. A missing file is reported and does not change the status, as in bzip2 1.0.8.

## Related

[bzip2(1)](bzip2.md), [bzmore(1)](bzmore.md), [less(1)](less.md), [zless(1)](zless.md)

[Manual page](../../userland/man/pages/man1/bzless.1) · [All commands](README.md)
