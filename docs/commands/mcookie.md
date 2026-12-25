<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mcookie.1. Do not edit it by hand. -->

# mcookie

Generate a random X authority cookie.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [2 test cases](../../userland/mcookie/suite).

## Usage

```
mcookie [OPTION]...
```

Print 128 random bits in lowercase hexadecimal. Additional input is mixed with the system random source and never replaces it.

## Options

- **`-f`**, **`--file FILE`**\
  Mix in bytes from FILE or use a dash for standard input.

- **`-m`**, **`--max-size N`**\
  Limit each extra source to N bytes. K and KiB multiply by 1024, and KB by 1000.

- **`-v`**, **`--verbose`**\
  Report source sizes to standard error.

[Manual page](../../userland/man/pages/man1/mcookie.1) · [All commands](README.md)
