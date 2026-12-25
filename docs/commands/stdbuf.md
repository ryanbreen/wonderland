<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/stdbuf.1. Do not edit it by hand. -->

# stdbuf

Request stream buffering for a command.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [4 test cases](../../userland/stdbuf/suite).

> [!NOTE]
> **What's missing:** Any effect on programs other than Wonderland's own and those built with Breenix's C library. [Limits](#limits) has more.

## Examples

Run a program that writes each line at once.

```sh
stdbuf -oL printenv
```

## Usage

```
stdbuf [-i MODE] [-o MODE] [-e MODE] COMMAND [ARG]...
```

Choose at least one stream. The command inherits the settings through the environment variables `_STDBUF_I`, `_STDBUF_O`, and `_STDBUF_E`, which it must read for itself (see [Limits](#limits)).

## Options

- **`-i MODE`**, **`-o MODE`**, **`-e MODE`**\
  Select standard input, output or error. Use 0 for immediate transfers, L for line buffering or a byte count with optional units such as KiB. Input refuses L.

## Limits

Only a program that reads the three variables obeys them. Wonderland's own programs that buffer their standard streams do, and so do programs that use Breenix's C library. stdbuf has no library to load into another program, as the GNU stdbuf has, so another COMMAND, or a script for another interpreter, buffers as it always does. stdbuf runs it after a warning on standard error, because the programs that it starts may obey the variables, as those of a shell do. A program that COMMAND starts in its turn, for example with env or timeout, is not checked.

The GNU stdbuf too changes nothing for a program that is linked statically, or that is set-user-ID for another user. It gives no warning.

## Related

[env(1)](env.md)

[Manual page](../../userland/man/pages/man1/stdbuf.1) · [All commands](README.md)
