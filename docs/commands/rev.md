<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/rev.1. Do not edit it by hand. -->

# rev

Reverse the characters of each input line.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [9 test cases](../../userland/rev/suite).

## Examples

Print a word backward: cba.

```sh
echo abc | rev
```

## Usage

```
rev [-0] [FILE]...
```

Keep the lines in their original order and reverse each line independently. Multibyte characters stay together. Without files, read standard input. A dash is the name of a file. Input that is not UTF-8 ends the run. The locale makes no difference: in the C locale the original stops at the first character outside of ASCII.

## Options

- **`-0`**, **`--zero`**\
  Records end with a zero byte instead of a newline.

## Related

[tac(1)](tac.md)

[Manual page](../../userland/man/pages/man1/rev.1) · [All commands](README.md)
