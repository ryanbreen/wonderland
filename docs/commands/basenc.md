<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/basenc.1. Do not edit it by hand. -->

# basenc

Encode binary data using a selected alphabet.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [18 test cases](../../userland/basenc/suite).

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

- **`--base16`**, **`--base58`**, **`--z85`**\
  Use hex digits, base58 or groups of four bytes encoded as five Z85 characters. The length of the input must be a multiple of four. If it is not, the text stops at a multiple of 30 KiB, and an error follows.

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
