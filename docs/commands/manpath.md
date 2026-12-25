<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/manpath.1. Do not edit it by hand. -->

# manpath

Show the search path for manual pages.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [17 test cases](../../userland/manpath/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Related](#related)

## Examples

Print where man looks for pages, without warnings.

```sh
manpath -q
```

Look in a directory of your own first.

```
MANPATH=$HOME/man: manpath -q
```

## Usage

```
manpath [OPTION...]
```

Print the hierarchies that [man(1)](man.md), [apropos(1)](apropos.md), and [whatis(1)](whatis.md) search, with colons between them.

If MANPATH is set, it is the path. If it begins or ends with a colon, or has two together, the configured path goes in that place.

The configured path has, for each directory in PATH, the hierarchies that [manpath(5)](manpath.5.md) maps it to. A directory that it does not map stands for man and share/man beside it or in it. The mandatory hierarchies follow. Those that do not exist are left out.

## Options

- **`-c`**, **`--catpath`**\
  Print where the hierarchies' indexes and formatted pages are kept instead.

- **`-C`**, **`--config-file=FILE`**\
  Read FILE instead of `~/.manpath`. The system's `/etc/manpath.config` is read after it ([manpath(5)](manpath.5.md)).

- **`-d`**, **`--debug`**\
  Show on standard error the configuration that was read.

- **`-g`**, **`--global`**\
  Print every hierarchy that `MANDB_MAP` names.

- **`-m`**, **`--systems=LIST`**\
  Print other systems' hierarchies, which are in directories of these names in each one. Names are separated by commas or colons, and "man" is this system, as is a list without any that exists.

- **`-q`**, **`--quiet`**\
  Do not warn that MANPATH is set.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, and 1 for a usage or configuration error.

## Environment

- **`MANPATH`**\
  The path, or part of it.

- **`PATH`**\
  The directories whose manual pages the configured path has.

- **`SYSTEM`**\
  The value of `-m` when neither `-m` nor MANPATH is given.

## Files

- **`/etc/manpath.config`**, **`~/.manpath`**\
  The configuration.

## Related

[man(1)](man.md), [manpath(5)](manpath.5.md), [mandb(8)](mandb.md)

[Manual page](../../userland/man/pages/man1/manpath.1) · [All commands](README.md)
