<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/catman.8. Do not edit it by hand. -->

# catman

Format manual pages ahead of time.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [8 test cases](../../userland/catman/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

## Examples

Make the index of your own pages, and then format those of two sections.

```sh
mandb ~/man
catman -M ~/man 1 8
```

## Usage

```
catman [OPTION...] [SECTION]...
```

Format each page in the given sections and keep the text, compressed, in a directory such as cat1. It is beside the hierarchy's index, which [mandb(8)](mandb.md) must have made. A page whose text is as new as the page itself is left alone.

Without SECTION, the sections are those in MANSECT, or else those of the SECTION line in the configuration, or else 1, n, l, 8, 3, 0, 2, 3type, 3posix, 3pm, 3perl, 3am, 5, 4, 9, 6, and 7.

Pages are formatted as [man(1)](man.md) formats them for a terminal of 80 columns, in UTF-8 without fonts. Tables are set. Equations and pictures are kept as they are in the source.

[man(1)](man.md) does not need the result. It formats a page when it is read.

## Options

- **`-C`**, **`--config-file=FILE`**\
  Read FILE instead of `~/.manpath`. The system's `/etc/manpath.config` is read after it ([manpath(5)](manpath.5.md)).

- **`-d`**, **`--debug`**\
  Show on standard error the configuration that was read.

- **`-M`**, **`--manpath=PATH`**\
  Format these colon-separated hierarchies. The default is MANPATH, or else every hierarchy that `MANDB_MAP` names in the configuration.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Limits

A file that a page includes may be in any of the hierarchies in the list, as [man(1)](man.md) has it, but nowhere else, and the place of a page itself adds none. The original looks only in the page's own, and leaves out the rest. The text of a page may be 64 MiB at most, expanded and with the files that it includes. A page that is a link to a file outside of the hierarchies is left out, and [man(1)](man.md) formats it itself.

Everybody may read a formatted page. So a page that not everybody may read is left out, and so is one that includes such a file, with a message that names the file.

## Exit status

0 on success, 1 for a usage, configuration, or operational error, and 3 when a page could not be formatted. The others are still formatted then, and the page's last text is kept. A directory that cannot be written is an operational error, and gives 1 even when a page failed too. A hierarchy without an index that can be read is named in a message and left out, which does not change the status.

## Environment

- **`MANPATH`**\
  The hierarchies to format without `-M`.

- **`MANSECT`**\
  The sections to format, separated by colons.

## Related

[man(1)](man.md), [nroff(1)](nroff.md), [manpath(5)](manpath.5.md), [mandb(8)](mandb.md)

[Manual page](../../userland/man/pages/man8/catman.8) · [All commands](README.md)
