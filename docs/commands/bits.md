<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bits.1. Do not edit it by hand. -->

# bits

Combine bit lists and masks.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [5 test cases](../../userland/bits/suite).

## Usage

```
bits [-blgm] [-w WIDTH] [SET]...
```

Write the union of decimal ranges and hexadecimal masks. Prefix a set with &, ^, or \~ to intersect, toggle, or clear its bits. With no sets, read one per input line. Select binary `(-b)`, grouped hex `(-g)`, ranges `(-l)`, or hex `(-m)`. The width defaults to 8192 and cannot exceed 131072. The reference release rejects `-e` and `-f`.

## Options

```
-b, --binary
-g, --grouped-mask
-e, --expand
-l, --list
-m, --mask
-w ARG, --width ARG
-f, --fail-width
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man1/bits.1) · [All commands](README.md)
