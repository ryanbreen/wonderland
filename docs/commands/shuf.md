<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/shuf.1. Do not edit it by hand. -->

# shuf

Sample records in random order.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [10 test cases](../../userland/shuf/suite).

## Examples

Draw three numbers from 1 to 20.

```sh
shuf -i 1-20 -n 3
```

## Usage

```
shuf [OPTION]... [FILE]
```

Draw without replacement from a file or standard input. With no count limit print a permutation of the input.

## Options

- **`-e`**, **`-i LO-HI`**\
  Draw from the argument list or from the inclusive integer range.

- **`-n N`**, **`-r`**\
  Stop after N draws or return each selection to the pool. With `-r` use a limit for finite output.

- **`-z`**, **`-o FILE`**, **`--random-source=FILE`**\
  Use NUL records, write to a named file or read randomness from a file.

## Related

[sort(1)](sort.md), [seq(1)](seq.md)

[Manual page](../../userland/man/pages/man1/shuf.1) · [All commands](README.md)
