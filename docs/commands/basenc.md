<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/basenc.1. Do not edit it by hand. -->

# basenc

Encode binary data using a selected alphabet.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [18 test cases](../../userland/basenc/suite).

> [!NOTE]
> **Limits:** The basenc of GNU Coreutils 9.7 has no `--base58`, so nothing of it was compared with Debian's.

## Examples

Write a file as hexadecimal digits.

```sh
basenc --base16 data
```

## Usage

```
basenc ENCODING [OPTION]... [FILE]
```

Select an alphabet explicitly. Input defaults to the standard stream. An input that is closed or cannot be read is an error.

## Options

- **`--base64`**, **`--base64url`**, **`--base32`**, **`--base32hex`**\
  Choose standard or URL-safe base64, or ordinary or extended hexadecimal base32.

- **`--base16`**\
  Use hexadecimal digits.

- **`--base58`**\
  Write the input as one number in base 58. The time grows with the square of its length: 100 KB take a fraction of a second, and 1 MB many seconds.

- **`--z85`**\
  Encode each group of four bytes as five Z85 characters. The length of the input must be a multiple of four. If it is not, the last part of the input, which starts at a multiple of 30 KiB, is not encoded, and an error follows.

- **`--base2msbf`**, **`--base2lsbf`**\
  Print bit digits starting with the high or low bit of each byte.

- **`-d`**, **`--decode`**\
  Recover the original bytes. Invalid input can leave a partial result before the error. The = padding of base64 and base32 can be missing at the end, or cut short where a newline follows it.

- **`-i`**, **`--ignore-garbage`**\
  Discard bytes outside the alphabet when decoding. An = is never discarded.

- **`-w N`**, **`--wrap=N`**\
  Break encoded lines at N columns instead of 76. Use zero for a continuous string. A number too large for this machine means the same.

## Related

[base32(1)](base32.md), [base64(1)](base64.md)

[Manual page](../../userland/man/pages/man1/basenc.1) · [All commands](README.md)
