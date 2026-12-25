<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tac.1. Do not edit it by hand. -->

# tac

Reverse records within each file.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [20 test cases](../../userland/tac/suite).

## Examples

Print the parts between commas in reverse order.

```sh
tac -s ',' fields
```

## Usage

```
tac [OPTION]... [FILE]...
```

Process files in the order given but print the last record of each first. A newline normally belongs to the preceding record.

## Options

- **`-s TEXT`**, **`-r`**\
  Split on TEXT, using an empty argument for NUL. With `-r` the separator is a regular expression.

- **`-b`**\
  Attach separators to the following text.

## Related

[rev(1)](rev.md), [cat(1)](cat.md)

[Manual page](../../userland/man/pages/man1/tac.1) · [All commands](README.md)
