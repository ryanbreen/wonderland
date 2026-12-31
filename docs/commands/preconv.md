<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/preconv.1. Do not edit it by hand. -->

# preconv

Make documents in any character set ready for troff.

Compared with **GNU groff 1.23.0**, the version in Debian 13, in 21 of its [27 test cases](../../userland/preconv/suite).

> [!NOTE]
> **Limits:** The sets are those of [iconv(1)](iconv.md). Bytes that are no character in the set become U+FFFD.

## Examples

```sh
preconv -e koi8-r letter.roff | groff -Tutf8
```

## Usage

```
preconv [-dr] [-D ENCODING] [-e ENCODING] [FILE...]
```

Copy each FILE, or standard input, with every character outside of ASCII as an escape sequence that [troff(1)](troff.md) reads, such as \\\[u00E9]. A FILE of `-` is standard input. [groff(1)](groff.md) does this with its option `-k`.

The first of these that is there says what set a FILE is in:

- **`1.`**\
  the option `-e`

- **`2.`**\
  the mark of the byte order at its start, for UTF-8, UTF-16, and UTF-32

- **`3.`**\
  a comment on its first or second line, such as .\\" -\*- coding: latin-1 -\*-

- **`4.`**\
  its text, when that is valid UTF-8

- **`5.`**\
  the option `-D`

- **`6.`**\
  ISO-8859-1, or windows-1252 for a text with characters that only that set has

## Options

- **`-d`**\
  Say on standard error how the set of each file is found.

- **`-D ENCODING`**\
  Read a file that does not say what it is in ENCODING.

- **`-e ENCODING`**\
  Read every file in ENCODING.

- **`-r`**\
  Do not name each file in a request, which messages take its name from.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, and 1 when a file could not be read, its set is not known, or the command line had a mistake.

## Related

[groff(1)](groff.md), [iconv(1)](iconv.md), [manconv(1)](manconv.md), [troff(1)](troff.md)

[Manual page](../../userland/man/pages/man1/preconv.1) · [All commands](README.md)
