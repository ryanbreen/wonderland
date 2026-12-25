<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lzmainfo.1. Do not edit it by hand. -->

# lzmainfo

Show the settings stored in `.lzma` files.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [13 test cases](../../userland/lzmainfo/suite).

## Examples

Show the sizes and settings of a compressed file.

```sh
lzmainfo old.lzma
```

## Usage

```
lzmainfo [--help] [--version] [FILE]...
```

Read the header of each `.lzma` file and show the uncompressed size, the dictionary size, and the numbers of literal context, literal position, and position bits. The size is Unknown if the stream ends with an end marker instead. A dash or no operands reads standard input.

MB is 1,048,576 bytes here. Sizes are rounded to the nearest one, and the exponent of the dictionary size is rounded down. The compressed data after the header is not checked.

## Exit status

Return 0 if every header was shown, or 1 for an error.

## Related

[lzma(1)](lzma.md), [lzmadec(1)](lzmadec.md), [xz(1)](xz.md)

[Manual page](../../userland/man/pages/man1/lzmainfo.1) · [All commands](README.md)
