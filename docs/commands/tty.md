<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tty.1. Do not edit it by hand. -->

# tty

Identify the terminal on standard input.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [5 test cases](../../userland/tty/suite).

## Examples

Tell by the exit status whether the input is a terminal.

```sh
tty -s
```

## Usage

```
tty [-s]
```

Print the device name and return zero for terminal input. For a pipe or a regular file print "not a tty" and return one.

## Options

- **`-s`**, **`--silent`**, **`--quiet`**\
  Give the result through the exit status alone.

## Related

[stty(1)](stty.md)

[Manual page](../../userland/man/pages/man1/tty.1) · [All commands](README.md)
