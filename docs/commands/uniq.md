<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/uniq.1. Do not edit it by hand. -->

# uniq

Collapse or select adjacent equal records.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 25 of its [26 test cases](../../userland/uniq/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Count how often each line is there.

```
LC_ALL=C sort names | uniq -c
```

Do the same without regard to capital letters.

```
LC_ALL=C sort -f names | uniq -ci
```

## Usage

```
uniq [OPTION]... [INPUT [OUTPUT]]
```

By default keep the first record in each run. Equal lines separated by other text belong to different runs. Omit the paths for standard input and output.

## Options

- **`-c`**, **`-d`**, **`-u`**, **`-D`**\
  Prefix the count, keep repeated runs, keep singletons or show every member of repeated runs.

- **`--all-repeated[=METHOD]`**, **`--group[=METHOD]`**\
  Delimit repeated runs or all runs. Use separate between groups or prepend before each. The all-runs form also accepts append and both.

- **`-f N`**, **`-s N`**, **`-w N`**, **`-i`**\
  Skip N fields, then N characters, compare no more than N characters, or take capital and small letters as equal. A field is a run of blanks and the characters after it up to the next blank. The locale says which characters are blanks, an em space for example but not a no-break space.

- **`-z`**\
  Use zero bytes as record boundaries.

## Limits

Two lines are equal when their bytes are, in every locale. `-i` also takes small letters as capital ones: those of ASCII, and in a locale with one byte for each character the others that `LC_CTYPE` has. Equal lines must be adjacent, and [sort(1)](sort.md) puts them together when the bytes decide its order, as with `LC_ALL=C`. In the order of a language, lines with other bytes that are equal there can stand between them, and uniq then has more than one run of the same line, as in the original.

`-w` counts the characters of each line. The GNU program takes the bytes of the first character that it compares, times N, so it compares more or less than N characters when some of them take more bytes than others, as in a line with accented letters.

`-f`, `-s`, and `-w` read each locale but C and POSIX as UTF-8, and a byte that is not part of a character as one.

## Related

[sort(1)](sort.md)

[Manual page](../../userland/man/pages/man1/uniq.1) · [All commands](README.md)
