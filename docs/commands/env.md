<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/env.1. Do not edit it by hand. -->

# env

Edit the environment for a command.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [13 test cases](../../userland/env/suite).

## Examples

Run a program with nothing in its environment but one variable.

```sh
env -i LANG=C printenv LANG
```

Set a variable for one command.

```sh
env TZ=UTC date
```

## Usage

```
env [OPTION]... [NAME=VALUE]... [COMMAND [ARG]...]
```

Apply removals before assignments. With no command print the resulting environment. Changes do not persist in the calling shell.

## Options

- **`-i`**, **`-u NAME`**, **`--env0-from=FILE`**\
  Start empty (also `-`), remove a variable or read NUL-separated assignments from a file or `-` for standard input.

- **`-C DIR`**, **`--chdir=DIR`**, **`-a ARG`**, **`-S TEXT`**\
  Change directory, replace argument zero or split TEXT into arguments.

- **`-0`**, **`-v`**\
  Terminate printed entries with NUL or trace the edits to standard error.

- **`--block-signal`**, **`--ignore-signal`**, **`--default-signal`**\
  Mask, discard or restore signals. Append =LIST of comma-separated names or numbers to limit the selection. `--list-signal-handling` reports masked and ignored signals. A real-time signal is RTMIN, RTMIN+N, RTMAX-N, or RTMAX. On Linux, RTMIN is 34, as in Debian. A static build uses that one itself, and refuses to mask, discard, or restore it. macOS has no real-time signals, and the names are refused there and on FreeBSD.

## Related

[printenv(1)](printenv.md)

[Manual page](../../userland/man/pages/man1/env.1) · [All commands](README.md)
