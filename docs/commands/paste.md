<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/paste.1. Do not edit it by hand. -->

# paste

Combine records from parallel inputs.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [8 test cases](../../userland/paste/suite).

## Examples

Put two files side by side, with a comma between them.

```sh
paste -d, names scores
```

## Usage

```
paste [OPTION]... [FILE]...
```

Take a line from each file to form an output row. Tabs separate the columns. Use `-` for standard input, including several times to consume successive lines.

## Options

- **`-d LIST`**\
  Cycle through the given separators. The escape \\0 omits a separator.

- **`-s`**, **`-z`**\
  Make a row from each file with `-s`. Read and write NUL records with `-z`.

## Related

[cut(1)](cut.md), [join(1)](join.md)

[Manual page](../../userland/man/pages/man1/paste.1) · [All commands](README.md)
