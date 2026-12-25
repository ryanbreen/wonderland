<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lexgrog.1. Do not edit it by hand. -->

# lexgrog

Show the names and summary in a manual page.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [44 test cases](../../userland/lexgrog/suite).

> [!NOTE]
> **Limits:** A compressed page that expands to more than 64 MiB cannot be read.

## Examples

Print the name and the summary that an index would have for a page.

```sh
lexgrog man1/foo.1
```

Do so for many pages, and show which preprocessors each one needs.

```sh
lexgrog -fw *.1
```

## Usage

```
lexgrog [OPTION...] FILE...
```

Read the NAME section of each manual page as [mandb(8)](mandb.md) does, and print a line for every name in it, with its summary. Use it to check that a new page can be found with [apropos(1)](apropos.md) and [whatis(1)](whatis.md). FILE may be compressed, and may include another page with a `.so` request. A FILE of `-` is standard input.

The section's title is NAME, or its translation in a number of languages. Its text has one or more names with commas between them, a dash, and a summary:

```
.SH NAME
foo, bar \- program that does something
```

A `.br`, `.sp`, or paragraph request begins another such line. Pages written with mdoc(7) macros use .Nm and .Nd instead.

## Options

- **`-c`**, **`--cat`**\
  The files are formatted pages.

- **`-d`**, **`--debug`**\
  Accepted for compatibility.

- **`-E`**, **`--encoding=ENCODING`**\
  The pages' character set. Without it, a page is in the set its first line declares, or else UTF-8 or the set of its folder's language, as in [man(1)](man.md). A backslash in it is one in every set.

- **`-f`**, **`--filters`**\
  Show the preprocessors each page needs, as letters: t for tbl, e for eqn, p for pic, g for grap, r for refer, and v for vgrind. A page may name them in a first line that begins with '\\" and a space.

- **`-m`**, **`--man`**\
  The files are page sources. This is the default.

- **`-w`**, **`--whatis`**\
  Show the names and summaries. This is the default, but not with `-f`.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 when every page had a name and summary, 1 for a usage error, and 2 when a file could not be read or had no usable NAME section.

## Related

[apropos(1)](apropos.md), [whatis(1)](whatis.md), [mandb(8)](mandb.md)

[Manual page](../../userland/man/pages/man1/lexgrog.1) · [All commands](README.md)
