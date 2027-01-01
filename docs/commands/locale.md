<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/locale.1. Do not edit it by hand. -->

# locale

Show the settings of the locale and the values of its categories.

Compared with **GNU C Library 2.41**, the version in Debian 13, in all of its [17 test cases](../../userland/locale/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Environment](#environment) · [Other commands](#other-commands) · [Files](#files) · [Related](#related)

## Examples

Show the character set and how numbers are written.

```sh
locale -ck charmap decimal_point thousands_sep
```

Print the names of the days in French.

```
LC_ALL=fr_FR.UTF-8 locale day
```

## Usage

```
locale [-ck] [NAME ...]
locale [-v] -a
locale -m
```

Without operands, print the language variables and the locale of each category. Quotes mark a category that has its locale from `LC_ALL` or LANG. For each category, the first of `LC_ALL`, the variable of the category, and LANG that is not empty names the locale, and C is the locale if there is none.

A NAME such as `LC_TIME` stands for all keywords of a category, and one such as day for a single keyword. The values appear in the order of the operands. The command stops at the first name that it does not know.

The values come from the compiled files of the locale, which [localedef(1)](localedef.md) writes and Debian installs. If a locale is missing, a warning names the variable that asks for it, and the values are those of the C locale. The locales C, POSIX, and C.UTF-8 are built in. On Breenix, a locale with UTF-8 needs no file for `LC_CTYPE` or `LC_COLLATE`, because the commands know the classes and the order of characters themselves. On macOS and FreeBSD, the values are those of the system's own text files, and `-a` lists their locales too.

## Options

- **`-a`**, **`--all-locales`**\
  List the locales that are built in, in the archive, and in the directories of `/usr/lib/locale`.

- **`-m`**, **`--charmaps`**\
  List the character maps in `/usr/share/i18n/charmaps`, or the character sets that are built in if none are there.

- **`-v`**, **`--verbose`**\
  With `-a`, write where each locale is and what its `LC_IDENTIFICATION` says. Those in the archive come first, and a name has at most 15 characters.

- **`-c`**, **`--category-name`**\
  Print the category on a line before the values of each operand.

- **`-k`**, **`--keyword-name`**\
  Put the keyword and an equals sign before each value. Strings are in double quotes.

- **`-?`**, **`--help`**, **`--usage`**, **`-V`**, **`--version`**\
  Show the options, the synopsis, or the release.

## Limits

A write that fails is an error with status 1, and the original says nothing and ends with 0. Without character maps in `/usr/share/i18n/charmaps`, `-m` in the original is an error. Without `/usr/lib/locale`, C.UTF-8 in the original gives a warning and stands for C. `LC_CTYPE` prints all keywords of the category, as in GNU, where the locale of macOS prints only the character set, which its start file for zsh reads. So `scripts/install.sh` leaves this command out there.

For a name without a character set, such as `fr_FR` or a link to a locale, charmap in that one is an empty line, and here the character set of the folder that the `LC_CTYPE` of that name is in, links followed.

## Environment

- **`LANG`**, **`LC_ALL`**, **`LC_COLLATE`**, **`LC_CTYPE`**, **`LC_MESSAGES`**, **`LC_TIME`**, **`...`**\
  The locales. A name with a slash is not that of a locale.

- **`LOCPATH`**\
  Directories with compiled locales, separated by colons. They take the place of `/usr/lib/locale`, except for the list of `-a`.

- **`PATH_LOCALE`**\
  The directory that takes the place of `/usr/share/locale` on macOS and FreeBSD.

## Other commands

date, ls, sort, printf, and the other commands that write dates or numbers read the same files, and only for the categories that they need. On macOS and FreeBSD they also read the files `LC_TIME` and `LC_NUMERIC` in `/usr/share/locale/NAME`, which the system has as text. As in the original, one category without a file gives the program the C locale in all of them, but for the shells, which [bash(1)](bash.md) describes. The locales C, POSIX, and C.UTF-8 need no file, and a system without any has only those until [localedef(1)](localedef.md) writes one. Breenix comes with `en_US.UTF-8`.

## Files

- **`/usr/lib/locale/locale-archive`**\
  The archive of locales.

- **`/usr/lib/locale/NAME`**\
  The compiled files of one locale.

- **`/usr/share/locale/locale.alias`**\
  Other names of locales.

## Related

[iconv(1)](iconv.md), [localedef(1)](localedef.md)

[Manual page](../../userland/man/pages/man1/locale.1) · [All commands](README.md)
