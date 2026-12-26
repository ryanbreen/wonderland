<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unexpand.1. Do not edit it by hand. -->

# unexpand

Replace runs of blanks with tabs.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [14 test cases](../../userland/unexpand/suite).

> [!NOTE]
> **Limits:** In every locale unexpand counts the columns that UTF-8 text takes on a terminal, so that the text after a tab lines up. The unexpand of GNU Coreutils 9.7 counts each byte as a column, and can put in other tabs after accented or East Asian text.

## Examples

Turn the spaces at the start of each line into tabs.

```sh
unexpand -t 4 --first-only source
```

## Usage

```
unexpand [OPTION]... [FILE]...
```

Compress indentation while keeping text at its original tab positions. The default spacing is eight columns.

## Options

- **`-a`**, **`--first-only`**\
  Include blanks within the line or explicitly restrict conversion to the prefix.

- **`-t LIST`**\
  Set one interval or increasing stops. A final /N uses multiples of N and +N repeats from the last stop. This selects all blanks unless `--first-only` is present.

## Related

[expand(1)](expand.md)

[Manual page](../../userland/man/pages/man1/unexpand.1) · [All commands](README.md)
