<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/readlink.1. Do not edit it by hand. -->

# readlink

Read symbolic link text or resolve a path.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [12 test cases](../../userland/readlink/suite).

## Examples

Print the file that a link leads to in the end.

```sh
readlink -f current
```

## Usage

```
readlink [OPTION]... FILE...
```

Without a resolution option print the stored link target, including any relative components. An ordinary file has no link text to read. Use realpath for `--relative-to` and `--relative-base`.

## Options

- **`-f`**, **`-e`**, **`-m`**\
  Resolve to an absolute path. Allow a missing final name with `-f`, require every name with `-e` or allow missing directories with `-m`. The last one of the three counts.

- **`-n`**, **`-z`**\
  Omit what ends the result of a single operand, or end results with NUL and not with a newline. With several operands `-n` is ignored with a warning.

- **`-q`**, **`-s`**, **`-v`**\
  Silence diagnostics with `-q` or `-s`, which is the default. Request them with `-v`. The last one of the three counts.

## Related

[realpath(1)](realpath.md), [ln(1)](ln.md)

[Manual page](../../userland/man/pages/man1/readlink.1) · [All commands](README.md)
