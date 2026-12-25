<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unlink.1. Do not edit it by hand. -->

# unlink

Remove a single file name.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [9 test cases](../../userland/unlink/suite).

## Examples

Remove one name of a file.

```sh
unlink old-link
```

## Usage

```
unlink NAME
```

Remove one directory entry. For a symbolic link this removes the link itself. Other hard links still name the file. A missing name, directory or extra operand produces an error.

## Related

[link(1)](link.md), [rm(1)](rm.md)

[Manual page](../../userland/man/pages/man1/unlink.1) · [All commands](README.md)
