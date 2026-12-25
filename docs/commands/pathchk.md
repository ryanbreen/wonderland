<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pathchk.1. Do not edit it by hand. -->

# pathchk

Check path names and portability.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [3 test cases](../../userland/pathchk/suite).

## Usage

```
pathchk [OPTION]... NAME...
```

Check each name against the local file system unless portable limits are requested.

## Options

- **`-p`**\
  Require portable characters, 14-byte components, and paths shorter than 256 bytes.

- **`-P`**\
  Reject empty names and components starting with a dash.

- **`--portability`**\
  Apply both sets of portable checks.

[Manual page](../../userland/man/pages/man1/pathchk.1) · [All commands](README.md)
