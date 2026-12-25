<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/apropos.1. Do not edit it by hand. -->

# apropos

Search the names and summaries of manual pages.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [40 test cases](../../userland/apropos/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Related](#related)

## Examples

Find the commands that copy or move something.

```sh
apropos -s 1 'copy|move'
```

Find the pages that have both words.

```sh
apropos -a file system
```

Use a pattern of the shell, which must fit a whole word.

```sh
apropos -w '*stat*'
```

## Usage

```
apropos [OPTION...] KEYWORD...
```

Print the name, section, and summary of each manual page that has a KEYWORD in its name or its summary. Letter case does not matter. Each keyword is an extended regular expression (regex(7)) unless an option says otherwise, and may match any part of the text. The pages come from the index that [mandb(8)](mandb.md) makes, so a page newer than its index is not found.

## Options

- **`-a`**, **`--and`**\
  Print only the pages that match every keyword.

- **`-e`**, **`--exact`**\
  Match a keyword only against whole names, and whole words of summaries.

- **`-C`**, **`--config-file=FILE`**\
  Read FILE instead of `~/.manpath`. The system's `/etc/manpath.config` is read after it ([manpath(5)](manpath.5.md)).

- **`-d`**, **`--debug`**\
  Show on standard error the configuration that was read.

- **`-l`**, **`--long`**\
  Print each whole summary. Otherwise a line that is longer than the terminal is wide is cut, and ends in three dots.

- **`-L`**, **`--locale=LOCALE`**\
  Search the pages of this locale's language first, in place of the environment's.

- **`-m`**, **`--systems=LIST`**\
  Search other systems' pages, which are in directories of these names in each hierarchy. Names are separated by commas or colons, and "man" is this system, as is a list without any that exists. `-M` overrides this.

- **`-M`**, **`--manpath=PATH`**\
  Search these colon-separated hierarchies instead of [manpath(1)](manpath.md)'s.

- **`-r`**, **`--regex`**\
  Treat keywords as regular expressions. This is the default.

- **`-s`**, **`--sections=LIST`**, **`--section=LIST`**\
  Search only these sections, separated by commas or colons. A digit alone also stands for the sections that begin with it, such as 3 for 3pm.

- **`-v`**, **`--verbose`**\
  Say when MANPATH replaces or extends the configured path.

- **`-w`**, **`--wildcard`**\
  Treat keywords as shell patterns (glob(7)). A pattern must match a whole name or a whole word of a summary. With `-e` it must match the whole summary.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 when a keyword matched, 1 for a usage or configuration error, 2 for a bad regular expression, and 16 when no keyword matched. With `-a` the status is also 0 when each page lacks some keyword, and nothing is printed.

## Environment

- **`MANPATH`**\
  The hierarchies to search, as [manpath(1)](manpath.md) explains.

- **`MANWIDTH`**\
  The width in columns to cut lines to. Without it, COLUMNS, the terminal's width, or 80 is used.

- **`LANGUAGE`**, **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**\
  The languages whose pages are searched first.

## Files

- **`index.db`**\
  The index that [mandb(8)](mandb.md) makes. A hierarchy without one is searched through its whatis file, if it has that: lines of a name, a section, and a summary, with tabs between them.

## Related

[whatis(1)](whatis.md), [man(1)](man.md), [manpath(1)](manpath.md), [mandb(8)](mandb.md)

[Manual page](../../userland/man/pages/man1/apropos.1) · [All commands](README.md)
