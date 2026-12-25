<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/groups.1. Do not edit it by hand. -->

# groups

List group memberships by name.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 3 of its [5 test cases](../../userland/groups/suite).

## Examples

Print the names of your groups.

```sh
groups
```

## Usage

```
groups [USER]...
```

With no operands show groups for the calling process. With account operands print each account followed by its group list. An unknown account causes an error. For numeric group IDs use id `-G`.

## Related

[id(1)](id.md)

[Manual page](../../userland/man/pages/man1/groups.1) · [All commands](README.md)
