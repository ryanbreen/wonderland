<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/look.1. Do not edit it by hand. -->

# look

Find dictionary entries by prefix.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [6 test cases](../../userland/look/suite).

## Usage

```
look [OPTION]... STRING [FILE]
```

Print matching lines from a sorted file. Without FILE use WORDLIST or `/usr/share/dict/words`, enabling dictionary order and case folding. Exit with status 1 for no match or a file error.

The file is searched by halves, for which its lines have to be in the order of their characters' numbers, as `LC_ALL=C sort` makes it, or `sort -f` for one that is looked at without case. When nothing is found that way, look reads all of the file, so a line that is out of order is found too. A pipe or a device is read from its start until the place of STRING is passed, and to its end only when no line matches. The original refuses those.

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
