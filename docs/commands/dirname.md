<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dirname.1. Do not edit it by hand. -->

# dirname

Extract the directory part of a path.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [4 test cases](../../userland/dirname/suite).

## Examples

Print the directory of a path, here src.

```sh
dirname src/main.rs
```

## Usage

```
dirname [-z] NAME...
```

Discard trailing slashes and the last path component. A name without a directory yields a dot. A path made of slashes yields the root directory. No lookup is needed.

## Options

- **`-z`**, **`--zero`**\
  Separate results with NUL so newlines in names remain unambiguous.

## Related

[basename(1)](basename.md)

[Manual page](../../userland/man/pages/man1/dirname.1) · [All commands](README.md)
