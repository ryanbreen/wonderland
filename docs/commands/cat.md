<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cat.1. Do not edit it by hand. -->

# cat

Join files on standard output.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [14 test cases](../../userland/cat/suite).

## Examples

Number the lines that are not empty, and make tabs and line ends visible.

```sh
cat -bET notes
```

Join two files into a third.

```sh
cat part1 part2 > whole
```

## Usage

```
cat [OPTION]... [FILE]...
```

Read the files in order. A dash reads standard input at that point. With no operands read standard input alone. A file that is the output too is an error where cat would read what it has written, and is left out.

## Options

- **`-n`**, **`--number`**, **`-b`**, **`--number-nonblank`**\
  Number output lines. With `-b`, blank lines get no number even if `-n` is also present.

- **`-s`**, **`--squeeze-blank`**\
  Keep only one line from each run of empty lines.

- **`-E`**, **`-T`**, **`-v`**\
  Show line endings with \$, tabs with `^I` or nonprinting bytes in visible notation. Use `-e` for `-vE`, `-t` for `-vT` and `-A` for `-vET`.

- **`-u`**\
  Accepted without changing the transfer mode.

## Related

[head(1)](head.md), [tail(1)](tail.md)

[Manual page](../../userland/man/pages/man1/cat.1) · [All commands](README.md)
