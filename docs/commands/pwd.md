<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pwd.1. Do not edit it by hand. -->

# pwd

Print the current directory as an absolute path.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [4 test cases](../../userland/pwd/suite).

## Examples

Print where you are, without symbolic links in the path.

```sh
pwd -P
```

## Usage

```
pwd [-L | -P]
```

Use `-P` to resolve symbolic links. This is the default unless `POSIXLY_CORRECT` is set.

## Options

- **`-L`**, **`--logical`**\
  Use PWD if it identifies the current directory. This can retain the symbolic links used to reach it.

## Related

[realpath(1)](realpath.md)

[Manual page](../../userland/man/pages/man1/pwd.1) · [All commands](README.md)
