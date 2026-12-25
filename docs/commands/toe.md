<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/toe.1. Do not edit it by hand. -->

# toe

List terminal names and descriptions.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [8 test cases](../../userland/toe/suite).

## Usage

```
toe [-ahs] [directory ...]
```

Print each primary name with its description. Use `-s` to sort by name, `-h` for directory headings, and `-a` to visit all search directories. With `-u` source, list the entries used by each description. With `-U` source, list entries that depend on each name.

[Manual page](../../userland/man/pages/man1/toe.1) · [All commands](README.md)
