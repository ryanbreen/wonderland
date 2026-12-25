<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/strings.1. Do not edit it by hand. -->

# strings

Locate printable runs in binary input.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in 10 of its [11 test cases](../../userland/strings/suite).

## Examples

List the text of at least 8 characters in a file, with its place.

```sh
strings -n 8 -t x data
```

## Usage

```
strings [OPTION]... [FILE]...
```

Read files or standard input and print each qualifying run separately.

## Options

- **`-a`**, **`-`**, **`-n COUNT`**, **`-w`**\
  Scan whole files, which is always done, set the minimum run length or include whitespace within runs.

- **`-e CODE`**\
  Use s or S for seven or eight bits. Use b or l for big or little endian 16-bit units and B or L for 32-bit units.

- **`-f`**, **`-t RADIX`**, **`-o`**, **`-s TEXT`**\
  Prefix names, show offsets in d, o or x notation, select octal offsets or change the string terminator.

A lone `-` is not a file: it means `-a`, as in the original. To read standard input, name no file, and no `-` either.

## Related

[od(1)](od.md), [hexdump(1)](hexdump.md)

[Manual page](../../userland/man/pages/man1/strings.1) · [All commands](README.md)
