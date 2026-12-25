<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/od.1. Do not edit it by hand. -->

# od

Display bytes as numbers or characters.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 31 of its [32 test cases](../../userland/od/suite).

> [!NOTE]
> **Limits:** fL and f16 mean the same on each kind of processor. The original reads the 80-bit format of x86 on an x86 processor. A row of more than 16 MiB is refused.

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
  Accept a trailing +OFFSET, normally octal. A final dot selects decimal and 0x selects hexadecimal.

- **`-t fSIZE`**\
  A floating value has 2, 4, 8, or 16 bytes: fH and f2 are half precision, fB is bfloat16, fF and f4 are single precision, fD and f8 are double precision, and fL and f16 are the long double of 64-bit ARM, which is IEEE 754 quadruple precision.

## Related

[hexdump(1)](hexdump.md), [xxd(1)](xxd.md)

[Manual page](../../userland/man/pages/man1/od.1) · [All commands](README.md)
