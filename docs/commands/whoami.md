<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/whoami.1. Do not edit it by hand. -->

# whoami

Print the effective account name.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 2 of its [3 test cases](../../userland/whoami/suite).

## Examples

Print the name of the user that you are now.

```sh
whoami
```

## Usage

```
whoami
```

Look up the process's effective user ID and print the corresponding name. This is the identity selected by id `-un`. An extra operand or missing account name causes an error.

## Related

[id(1)](id.md), [logname(1)](logname.md)

[Manual page](../../userland/man/pages/man1/whoami.1) · [All commands](README.md)
