<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/whatis.1. Do not edit it by hand. -->

# whatis

Print the summaries of manual pages.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [32 test cases](../../userland/whatis/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Related](#related)

## Examples

Print what the manual says about two names, in a line each.

```sh
whatis ls passwd
```

Look in one section only.

```sh
whatis -s 5 passwd
```

## Usage

```
whatis [OPTION...] KEYWORD...
```

Print the name, section, and summary of each manual page whose name is KEYWORD. Letter case does not matter. The pages come from the index that [mandb(8)](mandb.md) makes.

## Options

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
  Treat keywords as extended regular expressions that may match any part of a name.

- **`-s`**, **`--sections=LIST`**, **`--section=LIST`**\
  Search only these sections, separated by commas or colons. A digit alone also stands for the sections that begin with it, such as 3 for 3pm.

- **`-v`**, **`--verbose`**\
  Say when MANPATH replaces or extends the configured path.

- **`-w`**, **`--wildcard`**\
  Treat keywords as shell patterns (glob(7)) that must match a whole name.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 when a page matched, 1 for a usage or configuration error, 2 for a bad regular expression, and 16 when nothing matched.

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

[apropos(1)](apropos.md), [man(1)](man.md), [manpath(1)](manpath.md), [mandb(8)](mandb.md)

[Manual page](../../userland/man/pages/man1/whatis.1) · [All commands](README.md)
