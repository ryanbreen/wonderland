<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/namei.1. Do not edit it by hand. -->

# namei

Trace a pathname through directories and symbolic links.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [8 test cases](../../userland/namei/suite).

## Usage

```
namei [OPTION]... PATH...
```

Print each pathname followed by a line for each component. The first letter identifies the file type as in [ls(1)](ls.md). A symbolic link is followed by an arrow and its target. Indented lines resolve the target from the link's directory or from the root for an absolute target.

## Options

- **`-l`**, **`--long`**\
  Combine `-m`, `-o`, and `-v`.

- **`-m`**, **`--modes`**\
  Add permission bits to the type letter.

- **`-o`**, **`--owners`**\
  Show the owning user and group, using numbers for unknown IDs.

- **`-v`**, **`--vertical`**\
  Keep file details aligned and indent only the names.

- **`-n`**, **`--nosymlinks`**\
  Omit the indented target components.

- **`-x`**, **`--mountpoints`**\
  Use D for a directory at the root of a filesystem.

## Exit status

Return zero if every path resolves successfully.

[Manual page](../../userland/man/pages/man1/namei.1) · [All commands](README.md)
