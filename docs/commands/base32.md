<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/base32.1. Do not edit it by hand. -->

# base32

Encode bytes as base32 or decode base32 text.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [9 test cases](../../userland/base32/suite).

> [!NOTE]
> **Limits:** The encoding is fixed. Use basenc to select a different alphabet such as `--base16` or `--z85`.

## Examples

Encode a file in one long line.

```sh
base32 -w 0 data
```

## Usage

```
base32 [OPTION]... [FILE]
```

Read FILE or standard input. The alphabet uses capital letters and digits 2 through 7. A short final group uses = padding. For the alternate alphabet use basenc `--base32hex`. An input that is closed or cannot be read is an error.

## Options

- **`-d`**, **`--decode`**\
  Recover the original bytes. Invalid input can leave a partial result before the error. The = padding at the end can be missing, or cut short where a newline follows it.

- **`-i`**, **`--ignore-garbage`**\
  Discard bytes outside the alphabet when decoding. An = is never discarded.

- **`-w N`**, **`--wrap=N`**\
  Break encoded lines at N columns instead of 76. Use zero for a continuous string. A number too large for this machine means the same.

## Related

[basenc(1)](basenc.md), [base64(1)](base64.md)

[Manual page](../../userland/man/pages/man1/base32.1) · [All commands](README.md)
