<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/grpunconv.8. Do not edit it by hand. -->

# grpunconv

Restore password fields to group.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [2 test cases](../../userland/grpunconv/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Differences:** Without `/etc/group` at all, grpunconv reports that, and its exit status is 1. The original says nothing.
>
> With two lines of one name in gshadow, the original takes the password of the first, and the other is lost. It leaves an empty field of group empty, and loses the password.

## Usage

```
grpunconv [OPTIONS]
```

grpunconv copies each password of gshadow to group, and removes gshadow. Everyone can read group, and so the hashes in it. The administrators of the groups are lost. The old group is kept as group-. No copy of gshadow is made. Without gshadow, grpunconv does nothing.

[newgrp(1)](newgrp.md) then knows no password of a group, and lets only members in.

A line of group that is no entry stays in its place. Lines of gshadow for a name that group does not have go with the file. When group has two lines of one name, grpunconv changes nothing, and its exit status is 3. The same happens when group has x for a name, and the line of that name is damaged in either file, or gshadow has two of them, because a password would be lost. [grpck(8)](grpck.md) can delete such a line, and [vigr(8)](vigr.md) can correct it. grpunconv also refuses with status 3 when group has an empty field for a name with a password in gshadow, which would be lost. Put an x in the field with [vigr(8)](vigr.md). The locks of [vipw(8)](vipw.md) and the other account commands guard the change. While another program has one of them, grpunconv changes nothing and its exit status is 5.

## Options

- **`-R`**, **`--root DIR`**\
  Work on the account tree in DIR, which the caller owns.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Where it works

On Breenix, grpunconv refuses the running system with status 1, because other programs of Breenix read only shadowed files. `-R` names another tree.

On macOS the accounts are not in `/etc/passwd`, so grpunconv refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

FreeBSD keeps no hash in `/etc/passwd`, and has neither shadow(5) nor gshadow(5), so grpunconv refuses there.

[Manual page](../../userland/man/pages/man8/grpunconv.8) · [All commands](README.md)
