<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sg.1. Do not edit it by hand. -->

# sg

Run a command under a selected group through newgrp.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [2 test cases](../../userland/sg/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Usage

```
sg [-] GROUP [[-c] COMMAND]
```

The command runs under `/bin/sh` after newgrp has checked group access and installed the caller's identity. newgrp asks a nonmember for the group's password. A static build cannot check a password with the yescrypt hash (`$y$`) that Debian's passwd writes, and refuses it. [passwd(5)](passwd.5.md) says which hashes the builds check. Only a process without elevated IDs may select an offline tree.

## Options

- **`-c`**, **`--command TEXT`**\
  Execute TEXT with `/bin/sh`.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Print the program version.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so sg refuses there with status 1. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD only root can use sg, because the newgrp there takes no command.

[Manual page](../../userland/man/pages/man1/sg.1) · [All commands](README.md)
