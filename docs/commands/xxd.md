<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/xxd.1. Do not edit it by hand. -->

# xxd

Write a hex dump or reconstruct bytes from one.

Compared with **Vim 9.1.1230**, the version in Debian 13, in all of its [39 test cases](../../userland/xxd/suite).

> [!NOTE]
> **Limits:** With `-r`, text that is not part of a dump can give other bytes than in the original, which also looks for the rest of a line in the next one. With `-e`, a group that `-c` cuts short is shown like one at the end of the file.

## Examples

Print the first 32 bytes as plain hexadecimal digits.

```sh
xxd -p -l 32 data
```

## Usage

```
xxd [OPTION]... [INPUT [OUTPUT]]
```

Display addresses, grouped hexadecimal digits, and text. Omit paths to work between standard streams. OUTPUT is written over in place with `-r`, so a dump can patch a file.

A flag counts by its first letter alone, so `-ps` and `-plain` are both `-p`. Give each flag an argument of its own. Numbers are decimal, octal after 0, or hexadecimal after 0x. Blanks and a sign may come first, and text without digits counts as 0.

## Options

- **`-r`**, **`-p`**, **`-P`**\
  Reverse a dump, writing at its addresses. Combine `-r` with `-p` to read plain hex, or with `-b` to read bits. `-P` also selects plain format. Output that cannot seek, such as a pipe or FIFO, must have its addresses in order.

- **`-s OFFSET`**, **`-l N`**, **`-o OFFSET`**\
  Set the starting position, limit input length, or adjust displayed addresses. A negative position counts from the end, and one after a plus sign from where standard input is. `-s` 0 goes back to the start of standard input that is a file. A pipe or FIFO is read up to the position. With `-r`, `-s` moves the addresses, and with `-r` `-p` it is where the output starts.

- **`-a`**\
  Show a run of rows of zeros as its first row and an asterisk. The last row of the input is always shown. A second `-a` turns this off.

- **`-d`**, **`-E`**\
  Show addresses in decimal, or the text as EBCDIC.

- **`-R WHEN`**\
  Color each byte by its kind: always, never, or auto, which is the default and colors a terminal unless `NO_COLOR` is set.

- **`-c N`**, **`-g N`**, **`-e`**, **`-b`**, **`-u`**\
  Choose bytes per row or per group, show little-endian groups, print bits, or use uppercase hex. A row holds at most 256 bytes, except with `-p` or `-i`. The size of a little-endian group is a power of 2.

- **`-i`**, **`-n NAME`**, **`-C`**\
  Produce a C array, specify its identifier, or capitalize the identifier. With `-b` the values are binary. `-b`, `-e`, `-i`, and `-p` do not combine otherwise.

- **`-t`**\
  End the array of `-i` with a zero, for a string in C. The length does not count it. Without `-i` this changes nothing. The xxd of Debian 13 does not have this option yet.

## Exit status

1 for a mistake in the arguments, 2 for the input, 3 for the output, 4 for a position that the input cannot reach, 5 for an address that the output is already past, and 255 for a kind of dump that `-r` cannot read.

## Related

[hd(1)](hd.md), [od(1)](od.md)

[Manual page](../../userland/man/pages/man1/xxd.1) · [All commands](README.md)
