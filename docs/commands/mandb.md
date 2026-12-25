<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/mandb.8. Do not edit it by hand. -->

# mandb

Create or update the index of the manual pages.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [30 test cases](../../userland/mandb/suite).

> [!NOTE]
> **Limits:** A compressed page that expands to more than 64 MiB cannot be read, and gets no entry.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Index format](#index-format) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Related](#related)

## Examples

Bring the index of the manual pages up to date.

```sh
mandb
```

Make that of one directory from nothing.

```sh
mandb -c ~/man
```

Look for mistakes in its pages.

```sh
mandb -t ~/man
```

## Usage

```
mandb [OPTION...] [MANPATH]
```

Record the name and summary of every manual page in a hierarchy's index, for [apropos(1)](apropos.md), [whatis(1)](whatis.md), [catman(8)](catman.md), and [man(1)](man.md). MANPATH lists the hierarchies, separated by colons. Without it they are [manpath(1)](manpath.md)'s, and for the superuser every hierarchy that the system's configuration names, whatever MANPATH says.

A hierarchy has section directories, such as man1, with a page in each file, such as ls.1 or ls.1.gz. mandb reads only the section directories in which a page was added, changed, or removed since the index was made, and everywhere the pages that only include another or are links, because what they stand for may have changed. It adds the pages that are new or changed, removes the entries of pages that are gone, and adds the formatted pages in cat1 and the like that have no source. Directories named for a language, such as de or fr.UTF-8, are hierarchies too, and get indexes of their own.

It warns about files whose names or sections do not fit their directories, empty pages, pages that include a missing one, and pages without a usable NAME section, which [lexgrog(1)](lexgrog.md) shows how to check.

Only the superuser updates the indexes of the system's hierarchies. For anyone else mandb behaves as with `-u`.

## Options

- **`-c`**, **`--create`**\
  Read every page again and replace each index.

- **`-C`**, **`--config-file=FILE`**\
  Read FILE instead of `~/.manpath`. The system's `/etc/manpath.config` is read after it ([manpath(5)](manpath.5.md)).

- **`-d`**, **`--debug`**\
  Show on standard error the configuration that was read.

- **`-f`**, **`--filename=FILE`**\
  Update only the entries of this page, in the hierarchy it is in. The next update without `-f` reads the page's section directory again.

- **`-p`**, **`--no-purge`**\
  Keep the entries of pages that are gone.

- **`-q`**, **`--quiet`**\
  Print no warnings and no progress. Errors are still reported.

- **`-s`**, **`--no-straycats`**\
  Do not add formatted pages without a source.

- **`-t`**, **`--test`**\
  Only check the pages: print the warnings, and write nothing.

- **`-u`**, **`--user-db`**\
  Leave the indexes of the system's hierarchies alone.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Index format

The index is a text file in UTF-8, this project's own format. The first line is

```
wonderland-man-index 1
```

Each line after it has fields with a tab between them. In a field, \\t is a tab, \\n a newline, \\\\ a backslash, and \\xff a byte ff that is not UTF-8. A line that begins with D is a section directory, and has these fields:

the letter D, the directory's name, and its modification time in seconds and nanoseconds.

A directory without such a line is read at the next update. A line that begins with U is a file in a section directory that gave no entry, such as a page without a usable NAME section, and has these fields:

the letter U, the file's name, the section of its directory, and its modification time in seconds and nanoseconds.

A line that begins with E is a name, and has these fields:

the letter E, the name, the extension of its file (such as 3pm), the section of its directory (such as 3), the file's modification time in seconds and nanoseconds, the kind of entry, the page it stands for, the preprocessors the page needs (letters as in [lexgrog(1)](lexgrog.md)), the compression suffix of its file, and the summary.

The kinds are:

- **`A`**\
  A page.

- **`B`**\
  A page that only includes another, or a link to another.

- **`C`**\
  Another name in a page's NAME section. Only C and E name the page they stand for, and they leave the summary to that page's entry.

- **`D`**\
  A formatted page without a source.

- **`E`**\
  Another name in such a page.

An index is replaced whole by renaming a new file over it, so a reader never sees part of one.

## Exit status

0 when the indexes were updated, and 1 for a usage, configuration, or operational error, such as an index that cannot be written. The other hierarchies are still updated then. Warnings about pages do not change the status.

## Environment

- **`MANPATH`**\
  The hierarchies to index when none are given, as [manpath(1)](manpath.md) explains. The superuser's is not used.

## Files

- **`index.db`**\
  The index, in the directory that `MANDB_MAP` gives for the hierarchy ([manpath(5)](manpath.5.md)), or else in the hierarchy itself.

- **`/etc/manpath.config`**, **`~/.manpath`**\
  The configuration.

## Related

[apropos(1)](apropos.md), [lexgrog(1)](lexgrog.md), [man(1)](man.md), [manpath(1)](manpath.md), [whatis(1)](whatis.md), [manpath(5)](manpath.5.md), [accessdb(8)](accessdb.md), [catman(8)](catman.md)

[Manual page](../../userland/man/pages/man8/mandb.8) · [All commands](README.md)
