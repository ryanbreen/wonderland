<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/delgroup.8. Do not edit it by hand. -->

# delgroup

Remove a group.

Compared with **adduser 3.152**, the version in Debian 13, in all of its [4 test cases](../../userland/delgroup/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
delgroup [OPTION]... GROUP
```

delgroup removes GROUP from the group files. The exit values are those of [deluser(8)](deluser.md).

## Options

- **`--system`**\
  Remove only a system group, and accept that it does not exist.

- **`--only-if-empty`**\
  Keep a group that has members.

- **`--quiet`**, **`--verbose`**, **`--debug`**, **`--group`**, **`--remove-home`**\
  Accepted without effect.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`--version`**\
  Show version information and exit.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so delgroup refuses there with status 82, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

[Manual page](../../userland/man/pages/man8/delgroup.8) · [All commands](README.md)
