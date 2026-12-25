<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/colcrt.1. Do not edit it by hand. -->

# colcrt

Display text with half-line motion.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 10 of its [12 test cases](../../userland/colcrt/suite).

## Usage

```
colcrt [-2] [-] [file ...]
```

Read files in order or read standard input. Put underline marks on a separate row beneath the text. Use a lone dash or `--no-underlining` to suppress the marks. Use `-2` or `--half-lines` to print the intervening rows even when empty.

[Manual page](../../userland/man/pages/man1/colcrt.1) · [All commands](README.md)
