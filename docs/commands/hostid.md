<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hostid.1. Do not edit it by hand. -->

# hostid

Display the numeric host identifier.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [2 test cases](../../userland/hostid/suite).

## Usage

```
hostid [OPTION]
```

Print the local identifier as eight hexadecimal digits. Use the native four-byte value in `/etc/hostid` when available, then the IPv4 address of the local node. An unresolved node has identifier zero.

[Manual page](../../userland/man/pages/man1/hostid.1) · [All commands](README.md)
