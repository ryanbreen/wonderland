<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/basename.1. Do not edit it by hand. -->

# basename

Extract the last component of a path.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 6 of its [7 test cases](../../userland/basename/suite).

## Examples

Print the names without their ending: main and lib.

```sh
basename -s .rs main.rs lib.rs
```

## Usage

```
basename NAME [SUFFIX]
```

Ignore trailing slashes and print the final component. A matching suffix is removed unless that would remove the entire name. This is a text operation, so the path need not exist.

## Options

- **`-a`**, **`--multiple`**\
  Treat every operand as a path.

- **`-s TEXT`**, **`--suffix=TEXT`**\
  Apply the same suffix rule to several paths. This implies `-a`.

- **`-z`**, **`--zero`**\
  End each result with NUL.

## Related

[dirname(1)](dirname.md)

[Manual page](../../userland/man/pages/man1/basename.1) · [All commands](README.md)
