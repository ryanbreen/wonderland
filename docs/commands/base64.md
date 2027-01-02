<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/base64.1. Do not edit it by hand. -->

# base64

Encode bytes as base64 or decode base64 text.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [14 test cases](../../userland/base64/suite).

> [!NOTE]
> **Limits:** The encoding is fixed. Use basenc to select a different alphabet such as `--base16` or `--z85`.
>
> To decode, `-d` works everywhere. The older `-D` of macOS is no option here.

## Examples

Turn encoded text back into the file.

```sh
base64 -d data.b64 > data
```

## Usage

```
base64 [OPTION]... [FILE]
```

Read FILE or standard input. Each three bytes produce four alphabet characters, with = padding for a short final group. For the URL-safe alphabet use basenc `--base64url`. An input that is closed or cannot be read is an error.

## Options

- **`-d`**, **`--decode`**\
  Recover the original bytes. Invalid input can leave a partial result before the error. The = padding at the end can be missing, or cut short where a newline follows it.

- **`-i`**, **`--ignore-garbage`**\
  Discard bytes outside the alphabet when decoding. An = is never discarded.

- **`-w N`**, **`--wrap=N`**\
  Break encoded lines at N columns instead of 76. Use zero for a continuous string. A number too large for this machine means the same.

## Related

[basenc(1)](basenc.md), [base32(1)](base32.md)

[Manual page](../../userland/man/pages/man1/base64.1) · [All commands](README.md)
