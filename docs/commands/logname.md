<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/logname.1. Do not edit it by hand. -->

# logname

Print the login account for the terminal.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 2 of its [4 test cases](../../userland/logname/suite).

## Examples

Print the name that you logged in with.

```sh
logname
```

## Usage

```
logname
```

Look up the login associated with the terminal. A detached command can fail because it has no login to report. Use whoami to ask about effective credentials instead.

## Related

[whoami(1)](whoami.md), [id(1)](id.md)

[Manual page](../../userland/man/pages/man1/logname.1) · [All commands](README.md)
