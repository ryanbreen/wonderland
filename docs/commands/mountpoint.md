<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mountpoint.1. Do not edit it by hand. -->

# mountpoint

Test a mount boundary.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 4 of its [6 test cases](../../userland/mountpoint/suite).

> [!NOTE]
> **Limits:** A mount table of more than 256 MiB is refused.

## Usage

```
mountpoint [-qdx] [--nofollow] PATH
```

Test whether PATH starts a mounted filesystem.

## Options

- **`-q`**, **`--quiet`**\
  Suppress messages

- **`-d`**, **`--fs-devno`**\
  Print the mounted major and minor numbers

- **`-x`**, **`--devno`**\
  Print the device number of a block node

- **`--nofollow`**\
  Reject a final symbolic link

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

[Manual page](../../userland/man/pages/man1/mountpoint.1) · [All commands](README.md)
