<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/od.1. Do not edit it by hand. -->

# od

Display bytes as numbers or characters.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 35 of its [38 test cases](../../userland/od/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Show the first 64 bytes as hexadecimal numbers and as text.

```sh
od -A x -t x1z -N 64 data
```

## Usage

```
od [OPTION]... [FILE]...
```

Read blocks and prefix rows with their offsets. Repeated rows normally collapse to an asterisk. The files are read as one input. Each opens when the one before it has ended, so a file past the end of `-N` is not opened. A file that cannot be read is reported and left out, and the files after it are shown in full, where the original can show zeros in their place.

## Options

- **`-A RADIX`**, **`-j N`**, **`-N N`**\
  Use d, o, x or n for decimal, octal, hexadecimal or absent offsets. Skip bytes of the combined input with `-j`, which is an error when it is shorter, and cap the bytes read with `-N`. A device that can seek, such as `/dev/null`, takes all of the skip, as in the original. The rest of standard input is left for the next command.

- **`-t TYPE`**, **`-c`**, **`-x`**\
  Select named characters (a), escapes (c), signed, floating, octal, unsigned or hex values (d,f,o,u,x). Append a byte size and optionally z for text alongside. `-x` shows hex words.

- **`-w[N]`**, **`-v`**, **`--endian=ORDER`**\
  Set row size, retain duplicates or interpret words in big or little byte order.

- **`-S N`**, **`--strings[=N]`**\
  Extract terminated strings meeting the minimum length.

- **`-a`**, **`-b`**, **`-o`**, **`-B`**, **`-O`**\
  Use named characters or octal values. `-b` reads bytes, `-o` and `-B` read pairs and `-O` reads four bytes at once.

- **`-d`**, **`-D`**, **`-s`**, **`-i`**, **`-l`**\
  Read unsigned values of two or four bytes with `-d` or `-D`. Signed values use `-s` for two, `-i` for four and `-l`, `-I` or `-L` for eight.

- **`-f`**, **`-F`**, **`-e`**, **`-h`**, **`-H`**, **`-X`**\
  Read four-byte floats with `-f` or eight-byte floats with `-F` or `-e`. Use `-h` for two-byte hex and `-H` or `-X` for four-byte hex.

- **`--traditional`**\
  Accept a trailing +OFFSET, and after it a +LABEL for the first address. They are octal, or decimal with a final dot, or hexadecimal after 0x. A final b multiplies by 512, and B by 1024. Without this option, an offset is known as one after `--endian` and the options that choose a type by one letter, as in od `-c` +20. After any other, such as `-v`, `-N`, or `-t`, it is the name of a file.

- **`-t fSIZE`**\
  A floating value has 2, 4, 8, or 16 bytes: fH and f2 are half precision, fB is bfloat16, fF and f4 are single precision, fD and f8 are double precision, and fL and f16 are the long double of 64-bit ARM, which is IEEE 754 quadruple precision.

## Limits

A directory among the files is named in a message and adds no bytes. fL and f16 mean the same on each kind of processor. The original reads the 80-bit format of x86 on an x86 processor. A row of more than 16 MiB is refused.

An offset with a final dot, as in +10., is decimal, as POSIX has it. The original takes it as the name of a file. When `-N` ends a string of `-S`, the address is that of its first byte, where the original gives the one before.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale whose decimal mark floating values have. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, the mark is a point.

## Related

[hexdump(1)](hexdump.md), [xxd(1)](xxd.md)

[Manual page](../../userland/man/pages/man1/od.1) · [All commands](README.md)
