<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/true.1. Do not edit it by hand. -->

# true

Return a successful exit status.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 3 of its [7 test cases](../../userland/true/suite).

## Examples

Ignore a failed search when only the matching lines matter.

```sh
grep pattern report || true
```

## Usage

```
true [ARG]...
```

Use true where a shell command must succeed without producing output. Arguments are ignored unless the sole argument is one of the options below.

## Options

- **`--help`**\
  Print a usage summary to standard output.

- **`--version`**\
  Print version information to standard output.

## Exit status

Return 0 on success or 1 if an error prevents completion.

## Related

[false(1)](false.md), [test(1)](test.md)

[Manual page](../../userland/man/pages/man1/true.1) · [All commands](README.md)
