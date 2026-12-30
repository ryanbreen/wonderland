<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/locate.1. Do not edit it by hand. -->

# locate

Find indexed names by substring, shell pattern, or regular expression.

Compared with **GNU Findutils 4.10.0**, the version in Debian 13, in 35 of its [36 test cases](../../userland/locate/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** Only the LOCATE02 format is read. The older format of locate and that of slocate are refused.
>
> When one of several databases cannot be opened, the rest are still searched, and the exit status is 1. GNU locate stops there and reports success.

## Examples

Find files by a part of their name, in small or capital letters.

```sh
locate -i readme
```

## Usage

```
locate [OPTION]... PATTERN...
locate -S [OPTION]... [PATTERN]...
```

Read LOCATE02 files from `LOCATE_PATH` or `/var/cache/locate/locatedb`. Ordinary patterns can match anywhere. A shell wildcard pattern must match the whole selected name. By default any matching pattern is sufficient. Exit with status 1 when nothing matches.

## Options

- **`-d`**, **`--database PATH`**\
  Search a colon-separated list of databases.

- **`-i`**, **`--ignore-case`**\
  Fold letter case.

- **`-c`**, **`--count`**\
  Print the number of matches.

- **`-l`**, **`--limit N`**\
  Stop after N results.

- **`-r`**, **`--regex`**\
  Treat patterns as regular expressions.

- **`--regextype TYPE`**\
  Read regular expressions in the syntax TYPE: findutils-default, ed, emacs, gnu-awk, grep, posix-awk, awk, posix-basic, posix-egrep, egrep, posix-extended, posix-minimal-basic, or sed. The first is the default, and is the same as emacs.

- **`-e`**, **`--existing`**\
  Require the path to exist now.

- **`-E`**, **`--non-existing`**\
  Require the path to be absent.

- **`-L`**, **`--follow`**\
  With `-e` or `-E`, a symbolic link exists if what it points to does. This is the default.

- **`-P`**, **`-H`**, **`--nofollow`**\
  With `-e` or `-E`, test the link itself.

- **`-b`**, **`--basename`**\
  Search only the last path component.

- **`-w`**, **`--wholename`**\
  Search the complete name.

- **`-0`**, **`--null`**\
  Terminate paths with a zero byte.

- **`-A`**, **`--all`**\
  Require every pattern to match.

- **`-p`**, **`--print`**\
  Print paths even when counting.

- **`-S`**, **`--statistics`**\
  Say when each database was written and how large it is, and count its names, their bytes, and those with whitespace, with a newline, or with a byte above 127. With patterns, count only the names that match. Names are printed too under `-p`. The exit status is 0 even when nothing matches.

- **`--max-database-age DAYS`**\
  Warn about a database that is older than DAYS, which is 8 by default. A number below 0 turns the warning off.

- **`-m`**, **`--mmap`**, **`-s`**, **`--stdio`**\
  Accepted for other versions of locate. They change nothing, as in GNU locate.

## Environment

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose sequence says what is in a range such as \[a-c], as in [find(1)](find.md).

## Where it works

FreeBSD's own locate(1) has another database, `/var/db/locate.database`. Run [updatedb(1)](updatedb.md) here once before the first search. If root does, the database has the files that the user nobody can see.

[Manual page](../../userland/man/pages/man1/locate.1) · [All commands](README.md)
