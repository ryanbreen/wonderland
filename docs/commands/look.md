<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/look.1. Do not edit it by hand. -->

# look

Find dictionary entries by prefix.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [5 test cases](../../userland/look/suite).

## Usage

```
look [OPTION]... STRING [FILE]
```

Print matching lines from a sorted file. Without FILE use WORDLIST or `/usr/share/dict/words`, enabling dictionary order and case folding. Exit with status 1 for no match or a file error.

## Options

- **`-d`**, **`--alphanum`**\
  Compare letters, numbers, and blanks.

- **`-f`**, **`--ignore-case`**\
  Ignore letter case.

- **`-a`**, **`--alternative`**\
  Select `/usr/share/dict/web2`.

- **`-t`**, **`--terminate CHAR`**\
  End the key just after the first CHAR.

[Manual page](../../userland/man/pages/man1/look.1) · [All commands](README.md)
