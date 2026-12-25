<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/addgroup.8. Do not edit it by hand. -->

# addgroup

Create a group.

Compared with **adduser 3.152**, the version in Debian 13, in all of its [5 test cases](../../userland/addgroup/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
addgroup [OPTION]... GROUP
```

addgroup adds GROUP to the group files with the next free ID. A regular group gets an ID from 1000, and a system group one from 100 to 999.

## Options

- **`--system`**\
  Create a system group, or accept an existing one.

- **`--gid ID`**\
  Use this group ID.

- **`--firstgid ID`**\
  Choose a free ID from here.

- **`--lastgid ID`**\
  Up to here.

- **`--allow-bad-names`**, **`--allow-all-names`**\
  Permit periods, and a digit or an underscore in front, also. A name with any other character cannot be in the account files.

- **`--quiet`**, **`--verbose`**, **`--debug`**, **`--group`**, **`--home DIR`**, **`--shell PATH`**, **`--disabled-password`**, **`--disabled-login`**\
  Accepted without effect.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`--version`**\
  Show version information and exit.

## Exit status

- **`11`**, **`13`**\
  The group exists, or is not a system group as `--system` asks.

- **`21`**, **`22`**\
  The ID is in use, or no ID is free.

- **`31`**, **`51`**, **`54`**\
  The name is not valid, the options are wrong, or the caller is not root.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so addgroup refuses there with status 82, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

[Manual page](../../userland/man/pages/man8/addgroup.8) · [All commands](README.md)
