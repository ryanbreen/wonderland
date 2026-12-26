<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ln.1. Do not edit it by hand. -->

# ln

Make hard links or symbolic links.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [18 test cases](../../userland/ln/suite).

## Examples

Make a symbolic link with a relative path.

```sh
ln -sr data/latest current
```

## Usage

```
ln [OPTION]... TARGET... [DEST]
```

A hard link gives the same file another name. With a directory destination each link takes the last component of its target.

## Options

- **`-s`**, **`-r`**\
  Store a target path in a symbolic link. With `-sr` compute the path relative to the new link's directory.

- **`-L`**, **`-P`**\
  Hard link the referent or the symbolic link itself. Directory hard links are refused unless `-d` or `-F` requests an attempt.

- **`-f`**, **`-i`**, **`-n`**\
  Replace an entry, ask first or treat a destination link to a directory as a link to replace. [rm(1)](rm.md) says which answers are a yes.

- **`-t DIR`**, **`-T`**\
  Use DIR as the destination directory or treat DEST as the exact output name.

- **`-b`**, **`--backup[=CONTROL]`**, **`-S TEXT`**\
  Save replaced entries. Choose simple or numbered backups. Set the simple suffix with `-S`.

- **`-v`**, **`--verbose`**\
  Report each completed operation.

## Related

[link(1)](link.md), [readlink(1)](readlink.md)

[Manual page](../../userland/man/pages/man1/ln.1) · [All commands](README.md)
