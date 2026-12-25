<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/manconv.1. Do not edit it by hand. -->

# manconv

Convert a manual page to another character set.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [24 test cases](../../userland/manconv/suite).

> [!NOTE]
> **Limits:** A compressed page that expands to more than 64 MiB cannot be read.

## Examples

Print a page in UTF-8. If it is not UTF-8 already, read it as ISO-8859-1.

```sh
manconv -f UTF-8:ISO-8859-1 -t UTF-8 old.1
```

## Usage

```
manconv [OPTION...] [-f CODE[:CODE...]] -t CODE [FILE]
```

Write the manual page in FILE, or standard input, to standard output in another character set. Unlike [iconv(1)](iconv.md), it can be given several possible sets for the input, and uses the first one that the whole page fits. FILE may be compressed.

A page may declare its set in the first line, after any preprocessor letters:

```
'\" -*- coding: ISO-8859-1 -*-
```

That set is then used instead of the list, and the output's first line names the new one. That line is in the new set too, with the rest of the page.

In some sets the byte of a backslash is another character: a yen sign in `Shift_JIS`, a won sign in JOHAB, and often a letter in the national variants of ASCII. In a page it stays a backslash, because roff(7) reads it so. The byte of a tilde stays one where the set has an overline there. The character that would get one of these bytes counts as one that the new set lacks. ISO-2022-JP tells them apart, and all of them stay what they are.

Character sets are those of [iconv(1)](iconv.md) that can stand in a manual page, such as UTF-8, ASCII, the ISO-8859 family, KOI8-R, and CP1252.

## Options

- **`-d`**, **`--debug`**\
  Accepted for compatibility.

- **`-f`**, **`--from-code=CODE`**\
  The sets the page may be in, with colons between them, in the order to try. Put a set that accepts any bytes, such as ISO-8859-1, last. The default is UTF-8.

- **`-q`**, **`--quiet`**\
  Do not report text that fits no set.

- **`-t`**, **`--to-code=CODE`**\
  The set to write. With //TRANSLIT after it, a character that it lacks is written as similar ones, and with //IGNORE it is left out.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, 1 for a usage error or a file that cannot be read, and 2 when the text could not be converted. Nothing is written then.

## Related

[iconv(1)](iconv.md), [man-recode(1)](man-recode.md)

[Manual page](../../userland/man/pages/man1/manconv.1) · [All commands](README.md)
