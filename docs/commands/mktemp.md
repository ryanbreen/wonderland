<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mktemp.1. Do not edit it by hand. -->

# mktemp

Create a private temporary file or directory.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 11 of its [13 test cases](../../userland/mktemp/suite).

## Examples

Make a new directory for temporary files, and print its name.

```sh
mktemp -d -p /tmp run.XXXXXX
```

## Usage

```
mktemp [OPTION]... [TEMPLATE]
```

Replace the last run of at least three X characters and print the chosen path. Without a template use tmp.XXXXXXXXXX in the temporary directory.

## Options

- **`-d`**, **`-u`**, **`-q`**\
  Create a directory, suggest a name without reserving it or suppress creation errors. A name printed by `-u` may be taken before use.

- **`-p DIR`**, **`--tmpdir[=DIR]`**, **`-t`**\
  Place a relative template under DIR. The fallback is TMPDIR then `/tmp`. With `-t` give just one component.

- **`--suffix=TEXT`**\
  Append TEXT to a template ending in X.

## Related

[mkdir(1)](mkdir.md)

[Manual page](../../userland/man/pages/man1/mktemp.1) · [All commands](README.md)
