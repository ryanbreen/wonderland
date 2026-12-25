<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cut.1. Do not edit it by hand. -->

# cut

Select bytes, characters or fields from each record.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [24 test cases](../../userland/cut/suite).

## Examples

Print the names and the numbers of the accounts.

```sh
cut -d: -f1,3 /etc/passwd
```

Print the first ten characters of each line.

```sh
cut -c1-10 log
```

## Usage

```
cut [OPTION]... [FILE]...
```

Choose one unit and a comma list of positions starting at one. Use 2-5 for a range, `-5` for a prefix or 2- for the rest. Output follows input order.

## Options

- **`-b LIST`**, **`-c LIST`**, **`-n`**\
  Count bytes. `-c` also counts bytes, not characters, and `-n` has no effect.

- **`-f LIST`**, **`-d CHAR`**, **`-s`**\
  Select fields separated by tabs or CHAR. Suppress lines without a delimiter with `-s`.

- **`--complement`**, **`--output-delimiter=TEXT`**, **`-z`**\
  Invert the selection, choose an output separator or process NUL records.

## Related

[paste(1)](paste.md), [join(1)](join.md)

[Manual page](../../userland/man/pages/man1/cut.1) · [All commands](README.md)
