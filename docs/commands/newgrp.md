<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/newgrp.1. Do not edit it by hand. -->

# newgrp

Start a shell with the selected group. A dash requests a login environment.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [2 test cases](../../userland/newgrp/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Usage

```
newgrp [-] [GROUP]
```

With no group, return to the primary group. Nonmembers must supply a valid group password. [passwd(5)](passwd.5.md) says which hashes can be checked, and which program a yescrypt one needs. Login mode resets the environment and enters the home directory. Without it the caller's environment stays. Where newgrp is installed with rights of its own, the variables that steer a loader or a library, such as `LD_LIBRARY_PATH`, LOCPATH, and TMPDIR, are left out. Only a process without elevated IDs may select an offline tree.

## Options

- **`-c`**, **`--command TEXT`**\
  Execute TEXT with `/bin/sh`.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Print the program version.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so newgrp refuses there with status 1. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD newgrp takes the members of a group from `/etc/group`. There is no gshadow(5).

[Manual page](../../userland/man/pages/man1/newgrp.1) · [All commands](README.md)
