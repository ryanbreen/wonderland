<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/rmdir.1. Do not edit it by hand. -->

# rmdir

Remove empty directories.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 10 of its [11 test cases](../../userland/rmdir/suite).

## Examples

Remove an empty directory, and the one above it if that is then empty.

```sh
rmdir -p build/empty
```

## Usage

```
rmdir [OPTION]... DIRECTORY...
```

Entries inside a directory prevent its removal.

## Options

- **`-p`**, **`--parents`**\
  After removing a directory, try its parent and work back up the path.

- **`--ignore-fail-on-non-empty`**\
  Leave directories containing entries without reporting that condition as a failure. Other errors still count.

- **`-v`**, **`--verbose`**\
  Show each attempted removal.

## Related

[mkdir(1)](mkdir.md), [rm(1)](rm.md)

[Manual page](../../userland/man/pages/man1/rmdir.1) · [All commands](README.md)
