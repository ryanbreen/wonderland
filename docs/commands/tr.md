<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tr.1. Do not edit it by hand. -->

# tr

Translate, delete or squeeze input bytes.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [28 test cases](../../userland/tr/suite).

## Examples

Turn the text of the standard input into capital letters.

```sh
tr '[:lower:]' '[:upper:]'
```

Take the carriage returns out of a file from Windows.

```sh
tr -d '\r' < report.txt > report
```

Join the words of names with dashes in place of underscores.

```sh
tr _ - < names
```

## Usage

```
tr [OPTION]... ARRAY1 [ARRAY2]
```

Read standard input. Each byte in the first array maps to the byte at the same position in the second. Quote ranges, character classes and repetitions such as \[x\*] to keep the shell from expanding them. A standard input that is closed or cannot be read is an error.

## Options

Options come before the arrays. What follows the first array is another one, also when it starts with a dash.

- **`-c`**, **`-C`**\
  Use bytes outside the first array. If that has a character class, all of them must become the same byte.

- **`-d`**\
  Remove selected bytes instead of translating them.

- **`-s`**\
  After processing, collapse runs of a repeated byte from the last array.

- **`-t`**\
  Limit translation to the length of the shorter array.

## Related

[cut(1)](cut.md), [sed(1)](sed.md)

[Manual page](../../userland/man/pages/man1/tr.1) · [All commands](README.md)
