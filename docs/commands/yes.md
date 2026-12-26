<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/yes.1. Do not edit it by hand. -->

# yes

Repeat a line until the output closes.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 3 of its [9 test cases](../../userland/yes/suite).

## Examples

Print a line again and again, here until head has three.

```sh
yes ready | head -n 3
```

## Usage

```
yes [STRING]...
```

Join the operands with spaces, add a newline and keep writing the resulting bytes. With no operands the line contains y. Use `--` before text beginning with a dash.

## Related

[echo(1)](echo.md), [head(1)](head.md)

[Manual page](../../userland/man/pages/man1/yes.1) · [All commands](README.md)
