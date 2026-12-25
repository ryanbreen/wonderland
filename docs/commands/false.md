<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/false.1. Do not edit it by hand. -->

# false

Return a failing exit status.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 3 of its [7 test cases](../../userland/false/suite).

## Examples

Run the second command because the first one fails.

```sh
false || echo fallback
```

## Usage

```
false [ARG]...
```

Use false to make a shell condition fail without printing a diagnostic. Arguments are ignored unless the sole argument is one of the options below.

## Options

- **`--help`**\
  Print a usage summary to standard output.

- **`--version`**\
  Print version information to standard output.

## Exit status

Return 1, even after printing help or version information.

## Related

[test(1)](test.md), [true(1)](true.md)

[Manual page](../../userland/man/pages/man1/false.1) · [All commands](README.md)
