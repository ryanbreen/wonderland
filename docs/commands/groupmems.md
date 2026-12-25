<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/groupmems.8. Do not edit it by hand. -->

# groupmems

Manage a group membership list.

Compared with **shadow-utils 4.13.1** in all of its [4 test cases](../../userland/groupmems/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
groupmems [OPTIONS]
```

Choose one operation. Updates keep the public and protected membership lists together. The default target is the primary group of the caller.

## Options

- **`-a`**, **`--add LOGIN`**\
  Add a member.

- **`-d`**, **`--delete LOGIN`**\
  Remove a member and their administrator entry.

- **`-g`**, **`--group NAME`**\
  Choose a group as administrator.

- **`-l`**, **`--list`**\
  Print the members.

- **`-p`**, **`--purge`**\
  Empty the member list.

- **`-R`**, **`--root DIR`**\
  Select an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so groupmems refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

[Manual page](../../userland/man/pages/man8/groupmems.8) · [All commands](README.md)
