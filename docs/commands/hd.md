<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hd.1. Do not edit it by hand. -->

# hd

Display hexadecimal bytes alongside printable text.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [5 test cases](../../userland/hd/suite).

## Examples

Show 32 bytes of a file, from byte 16 on.

```sh
hd -s 16 -n 32 data
```

## Usage

```
hd [OPTION]... [FILE]...
```

With no explicit display format use the canonical view of hexdump `-C`. Read standard input if there are no files.

## Options

- **`-b`**, **`-X`**, **`-c`**, **`-C`**\
  Print individual bytes in octal, hex, or character notation. `-C` pairs hexadecimal bytes with a text column.

- **`-d`**, **`-o`**, **`-x`**\
  Interpret two-byte words as decimal, octal, or hexadecimal.

- **`-s N`**, **`-n N`**, **`-v`**\
  Skip initial bytes, limit the bytes read, or keep repeated rows instead of collapsing them.

- **`-e FORMAT`**, **`-f FILE`**\
  Give a format directly, or load formats from a file, as [hexdump(1)](hexdump.md) describes.

- **`-L[WHEN]`**, **`--color[=WHEN]`**\
  Color the fields whose format names a color: always, never, or auto.

## Related

[hexdump(1)](hexdump.md), [xxd(1)](xxd.md)

[Manual page](../../userland/man/pages/man1/hd.1) · [All commands](README.md)
