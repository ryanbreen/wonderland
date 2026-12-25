<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mesg.1. Do not edit it by hand. -->

# mesg

Control messages to a terminal.

Compared with **util-linux 2.38.1** in all of its [8 test cases](../../userland/mesg/suite).

## Examples

Refuse messages from other users on this terminal.

```sh
mesg n
```

## Usage

```
mesg [-v] [y|n]
```

Use the first terminal among standard input, output, and error. With no operand, report its group write setting. Use y to enable group writes or n to clear group and other writes. The verbose option (`-v`) reports the result.

## Exit status

Return zero when enabled, one when disabled, for an invalid option, or for an invalid operand on a terminal, and two on other errors or without a terminal.

## Related

[who(1)](who.md), [tty(1)](tty.md)

[Manual page](../../userland/man/pages/man1/mesg.1) · [All commands](README.md)
