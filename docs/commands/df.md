<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/df.1. Do not edit it by hand. -->

# df

Report space on mounted filesystems.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [25 test cases](../../userland/df/suite).

## Examples

Show how full the main file system is, and its type.

```sh
df -hT /
```

## Usage

```
df [OPTION]... [FILE]...
```

Without paths, report mounted filesystems. Of several mounts of one filesystem the one with the shortest path is shown. A path selects its containing filesystem regardless of the size of the file itself. A question mark stands for each control character of a name, such as a line break.

## Options

- **`-a`**, **`-l`**, **`-t TYPE`**, **`-x TYPE`**\
  Include empty and duplicate mounts, keep local mounts, select a type or exclude a type. With `-a`, a mount that another one covers, or that may not be looked at, has dashes for its type and figures. The original shows the figures of the mount on top where both have the same source.

- **`-h`**, **`-H`**, **`-k`**, **`-m`**, **`-B SIZE`**\
  Scale by powers of 1024 or 1000, or count in KiB, MiB or units of SIZE.

- **`-i`**, **`-T`**, **`-P`**\
  Count inodes, show filesystem types or use a portable table.

- **`--output[=FIELDS]`**, **`--total`**\
  Select comma-separated columns such as source,fstype,used,avail,target or request all fields. Append a combined row with `--total`.

- **`--sync`**, **`--no-sync`**\
  Flush writes first or measure immediately (the default). The compatibility flag `-v` has no effect.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. A decimal mark in a size of `-h` is that of the locale. `--block-size='1` also puts its marks between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Related

[du(1)](du.md), [stat(1)](stat.md)

[Manual page](../../userland/man/pages/man1/df.1) · [All commands](README.md)
