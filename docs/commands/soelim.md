<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/soelim.1. Do not edit it by hand. -->

# soelim

Put the files that a document names into it.

Compared with **GNU groff 1.23.0**, the version in Debian 13, in 16 of its [20 test cases](../../userland/soelim/suite).

> [!NOTE]
> **Limits:** Files may name each other 100 deep, and all of their text may have 64 MiB.

## Examples

```sh
soelim -I chapters book.roff | tbl | nroff
```

## Usage

```
soelim [-Crt] [-I FOLDER] [FILE...]
```

Copy each FILE, or standard input, with the text of the file NAME in the place of every line `.so` *NAME*, so that a program such as [tbl(1)](tbl.md) sees all of a document. A FILE of `-` is standard input. [groff(1)](groff.md) does this with its option `-s`.

A backslash and a space stand for a space in a NAME, and \\e for a backslash.

## Options

- **`-C`**\
  Know `.so` whatever follows the name of the request.

- **`-I FOLDER`**\
  Look for files in FOLDER before the current one, unless their names begin with a slash. This option can be repeated.

- **`-r`**\
  Do not say in requests which file and line the text comes from.

- **`-t`**\
  Say it in comments of TeX instead.

- **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, and 1 when a file could not be read or the command line had a mistake.

## Related

[groff(1)](groff.md), [troff(1)](troff.md), [zsoelim(1)](zsoelim.md)

[Manual page](../../userland/man/pages/man1/soelim.1) · [All commands](README.md)
