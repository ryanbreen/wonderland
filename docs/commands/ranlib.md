<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ranlib.1. Do not edit it by hand. -->

# ranlib

Refresh the symbol index of an archive.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in 10 of its [13 test cases](../../userland/ranlib/suite).

> [!NOTE]
> **Limits:** An index has the names of ELF objects only, those that GCC made for link-time optimization included, with what only the machine code of such an object defines. When the names of a damaged member cannot be read, a message names it, the index has those of all other members, and the status is 0.

## Usage

```
ranlib [-D|-U] [-t] [@FILE] ARCHIVE ...
```

Rebuild each archive index with the same writer as ar s, which replaces the archive as ar does. The index associates defined external names with the archive members that supply them. In messages on a terminal, control characters in names appear as backslash escapes.

## Options

- **`-D`**\
  Use reproducible metadata. This is the default.

- **`-U`**\
  Use current metadata when writing the index.

- **`-t`**\
  Update just the date of an existing index. An archive without an index fails.

- **`@FILE`**\
  Take the words in FILE as arguments here. Quotes and backslashes keep blanks in a word. A name that cannot be read is an archive.

- **`--plugin FILE`**\
  Accepted, without effect: the names in objects for link-time optimization are found without the compiler's plugin.

## Exit status

1 when an archive could not be updated or none was named, and else 0. An option that ranlib does not have is named in a message and left out, which does not change the status, as with the original.

## Related

[ar(1)](ar.md), [nm(1)](nm.md)

[Manual page](../../userland/man/pages/man1/ranlib.1) · [All commands](README.md)
