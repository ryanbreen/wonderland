<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/whereis.1. Do not edit it by hand. -->

# whereis

Locate commands, manuals, and sources.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [6 test cases](../../userland/whereis/suite).

## Examples

Look up the command and manual for cat, then the source for grep.

```sh
whereis -bm cat -s grep
```

## Usage

```
whereis [OPTION]... NAME...
```

Search by final path component. Print each requested name and the matching paths. By default, search standard installation directories and include directories from PATH and MANPATH.

## Options

- **`-b`**, **`-m`**, **`-s`**\
  Select binaries, manuals, and sources respectively. Combine these options to select several classes. A selector after a name starts a new selection for subsequent names.

- **`-B DIR...`**, **`-M DIR...`**, **`-S DIR...`**\
  Replace the binary, manual, or source search directories.

- **`-f`**\
  End a directory list and resume name processing.

- **`-g`**\
  Treat names as shell patterns. Quote them to prevent shell expansion.

- **`-u`**\
  Report found names with missing or duplicate entries in selected classes.

- **`-l`**\
  Print the search directories.

[Manual page](../../userland/man/pages/man1/whereis.1) · [All commands](README.md)
