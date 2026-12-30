<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/grpconv.8. Do not edit it by hand. -->

# grpconv

Move password fields into gshadow.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [2 test cases](../../userland/grpconv/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Differences](#differences) for what is missing or different.

## Usage

```
grpconv [OPTIONS]
```

grpconv makes gshadow agree with group, or makes a new gshadow. A user or group of group without an entry in gshadow gets one. A password in group moves to gshadow, and x takes its place. An entry of gshadow that group does not have is removed. The members in gshadow become those in group, and the administrators stay. Each file that changes is first copied to a file with `-` at the end of its name. If the old group has a password, only root can read its copy. The copy of gshadow keeps its group, which can at most read it.

A line of group or gshadow that is no entry stays in its place. When group has two lines of one name, grpconv changes nothing, and its exit status is 3. [grpck(8)](grpck.md) can repair that. The locks of [vipw(8)](vipw.md) and the other account commands guard the change. While another program has one of them, grpconv changes nothing and its exit status is 5.

## Options

- **`-R`**, **`--root DIR`**\
  Work on the account tree in DIR, which the caller owns.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Differences

Without `/etc/group` at all, grpconv reports that, and its exit status is 1. The original says nothing.

When the field of a group in group is empty and gshadow has a password, or a lock such as ! or \*, grpconv keeps that, puts x in group, and says so. The original puts the empty field in gshadow.

A new gshadow has the group and the mode of the other of shadow and gshadow. Without that one, it has mode 0640 and the group named shadow, or mode 0600 if group has no such name. That of the original has mode 0440.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so grpconv refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

FreeBSD keeps no hash in `/etc/passwd`, and has neither shadow(5) nor gshadow(5), so grpconv refuses there.

[Manual page](../../userland/man/pages/man8/grpconv.8) · [All commands](README.md)
