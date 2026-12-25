<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/echo.1. Do not edit it by hand. -->

# echo

Print words separated by spaces.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [12 test cases](../../userland/echo/suite).

## Examples

Print two words with a tab between them.

```sh
echo -e 'left\tright'
```

## Usage

```
echo [-neE]... [WORD]...
```

End the line with a newline unless `-n` is present. A word containing an unknown option letter starts the data, as does `--`.

## Options

- **`-e`**, **`-E`**\
  Expand backslash sequences such as \\t and \\n or treat them literally. With expansion, \\c ends output immediately.

## Related

[printf(1)](printf.md)

[Manual page](../../userland/man/pages/man1/echo.1) · [All commands](README.md)
