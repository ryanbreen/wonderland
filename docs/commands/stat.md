<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/stat.1. Do not edit it by hand. -->

# stat

Show file metadata or filesystem statistics.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 21 of its [22 test cases](../../userland/stat/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Print the name, the size, and the time of the last change.

```sh
stat -c '%n %s %y' report
```

## Usage

```
stat [OPTION]... FILE...
```

Inspect the named entry, including a link itself. Use a dash for standard input in file mode.

## Options

- **`-L`**, **`-f`**, **`-t`**\
  Follow links, switch to the containing filesystem or request terse records.

- **`-c FORMAT`**, **`--printf=FORMAT`**\
  Expand fields for each operand. Only `-c` adds a newline. `--printf` interprets backslash escapes.

- **`--cached=MODE`**\
  Request default, always or never caching.

- **`% fields`**\
  For files use %n for name, %s for bytes, %i for inode, %a for mode, %U and %G for owner and group, %x, %y and %z for access, modification and change times. With `-f` use %T for type and %b, %f and %a for total, free and available blocks. The type has the name that the original gives it, such as `ext2/ext3` for the three that share one number, or `UNKNOWN` and the number where it has none.

## Limits

With `QUOTING_STYLE=escape`, %N puts a backslash before a space, as [ls(1)](ls.md) does. The original leaves the space alone.

An owner or a group whose name cannot be found is shown as UNKNOWN. [id(1)](id.md) says which sources of names there are on Linux.

The options are those of GNU: `-c` %s prints what `-f` %z prints on macOS, where `-f` takes a format. Here `-f` is for the file system.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. A time with a precision, as in %.2Y, has its decimal mark. The flag ', as in %'s, puts its marks between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

- **`QUOTING_STYLE`**\
  How %N quotes a name: literal, shell, shell-always, shell-escape, shell-escape-always, c, c-maybe, escape, locale, or clocale. Another value gives a warning, and %N quotes as shell-escape-always.

## Related

[ls(1)](ls.md), [df(1)](df.md)

[Manual page](../../userland/man/pages/man1/stat.1) · [All commands](README.md)
