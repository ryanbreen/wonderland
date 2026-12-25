<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zforce.1. Do not edit it by hand. -->

# zforce

Restore missing gzip suffixes.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 2 of its [3 test cases](../../userland/zforce/suite).

## Usage

```
zforce FILE...
```

Append `.gz` to gzip files with missing suffixes. Leave ordinary files and recognized gzip names alone. An existing destination is never overwritten.

[Manual page](../../userland/man/pages/man1/zforce.1) · [All commands](README.md)
