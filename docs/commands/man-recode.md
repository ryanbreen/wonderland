<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/man-recode.1. Do not edit it by hand. -->

# man-recode

Convert manual pages to another character set.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [10 test cases](../../userland/man-recode/suite).

> [!NOTE]
> **Limits:** A compressed page that expands to more than 64 MiB cannot be read.

## Examples

Turn pages into UTF-8, in place.

```sh
man-recode -t UTF-8 --in-place man1/*.1
```

## Usage

```
man-recode -t CODE {--suffix SUFFIX | --in-place} FILE...
```

Convert each manual page to the character set CODE. A page is in the set that its first line declares ([manconv(1)](manconv.md)), or else UTF-8. The result's first line declares the new one if it declared any.

A page with a character that CODE lacks is reported and not converted, unless //IGNORE or //TRANSLIT follows CODE.

A backslash and a tilde stay what they are in every set, as in [manconv(1)](manconv.md).

The set of an undeclared page that is not UTF-8 is unknown. Its result has the same bytes when CODE is UTF-8. Otherwise it is reported and not converted, or with //IGNORE lacks the bytes that do not decode. [manconv(1)](manconv.md) converts such a page when it is told the set.

A compressed page's result is not compressed, and its name has no compression suffix. When another file has the result's name, that is an error, and both files stay as they are. With `--in-place` a file's mode is kept, and a symbolic link stays while the file it names is converted. A link to a compressed page still has that page's old name.

Character sets are those of [iconv(1)](iconv.md) that can stand in a manual page, such as UTF-8, ASCII, the ISO-8859 family, KOI8-R, and CP1252.

## Options

- **`-d`**, **`--debug`**\
  Accepted for compatibility.

- **`--in-place`**\
  Replace each file with its result, all at once.

- **`-q`**, **`--quiet`**\
  Do not report text that does not fit. The exit status still tells.

- **`--suffix=SUFFIX`**\
  Write each result to a new file, with SUFFIX added to the name. The file must not exist yet.

- **`-t`**, **`--to-code=CODE`**\
  The set to write. With //TRANSLIT after it, a character that it lacks is written as similar ones, and with //IGNORE it is left out.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 when every page was converted, and nonzero otherwise.

## Related

[iconv(1)](iconv.md), [manconv(1)](manconv.md)

[Manual page](../../userland/man/pages/man1/man-recode.1) · [All commands](README.md)
