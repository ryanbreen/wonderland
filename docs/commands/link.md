<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/link.1. Do not edit it by hand. -->

# link

Add another directory entry for a file.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [9 test cases](../../userland/link/suite).

## Examples

Give a file a second name.

```sh
link report report.saved
```

## Usage

```
link FILE NAME
```

Create a hard link. Both names then identify the same file, so an edit through one is visible through the other. NAME must be new and on the same filesystem. Use ln for replacement or symbolic links.

## Related

[ln(1)](ln.md), [unlink(1)](unlink.md)

[Manual page](../../userland/man/pages/man1/link.1) · [All commands](README.md)
