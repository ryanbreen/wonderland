<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/printenv.1. Do not edit it by hand. -->

# printenv

Print environment values in operand order.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [5 test cases](../../userland/printenv/suite).

## Examples

Print the values of two variables.

```sh
printenv PATH TERM
```

## Usage

```
printenv [-0] [NAME]...
```

With names, print only their values. A missing variable produces no line and makes the command fail. With no names, print all entries as `NAME=VALUE`.

## Options

- **`-0`**, **`--null`**\
  Use a zero byte after each result so embedded newlines stay inside the value.

## Related

[env(1)](env.md)

[Manual page](../../userland/man/pages/man1/printenv.1) · [All commands](README.md)
