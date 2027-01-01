<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/realpath.1. Do not edit it by hand. -->

# realpath

Resolve absolute paths or express them relative to a directory.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [11 test cases](../../userland/realpath/suite).

> [!NOTE]
> **Limits:** The reference is the version in Debian 13. `-E` and `--canonicalize` are from a later one.

## Examples

Print a path as it is from here.

```sh
realpath --relative-to=. src/main.rs
```

## Usage

```
realpath [OPTION]... FILE...
```

Resolve each name, allowing a missing last component by default.

## Options

- **`-e`**, **`-m`**, **`-E`**\
  Require all components, permit absent directories or allow only the final name to be absent. Whatever stands before a slash must be a directory, except with `-m`.

- **`-L`**, **`-P`**, **`-s`**, **`--no-symlinks`**\
  Handle .. before links, follow links first or keep symbolic link names without expansion. The last one counts. With `-s` alone, only a name before a final slash, . or .. has to exist.

- **`--relative-to=DIR`**, **`--relative-base=DIR`**\
  Measure paths from the first directory. Restrict relative results to paths under the second. With `-e` both must be directories.

- **`-q`**, **`-z`**\
  Hide lookup errors or terminate each path with NUL.

## Related

[readlink(1)](readlink.md), [pwd(1)](pwd.md)

[Manual page](../../userland/man/pages/man1/realpath.1) · [All commands](README.md)
