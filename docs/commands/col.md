<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/col.1. Do not edit it by hand. -->

# col

Reorder lines after reverse cursor motion.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [11 test cases](../../userland/col/suite).

## Usage

```
col [OPTION]...
```

Read standard input and write rows in forward order, preserving overstrikes.

## Options

- **`-b`**, **`--no-backspaces`**\
  Keep only the last glyph at each position.

- **`-x`**, **`--spaces`**\
  Fill gaps with spaces.

- **`-h`**, **`--tabs`**\
  Use tabs where possible.

- **`-f`**, **`--fine`**\
  Retain half-line positions.

- **`-l`**, **`--lines N`**\
  Buffer at least N lines for reverse motion.

- **`-p`**, **`--pass`**\
  Preserve unrecognized control sequences.

[Manual page](../../userland/man/pages/man1/col.1) · [All commands](README.md)
