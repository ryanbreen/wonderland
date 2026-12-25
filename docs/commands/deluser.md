<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/deluser.8. Do not edit it by hand. -->

# deluser

Remove a user, or take one out of a group.

Compared with **adduser 3.152**, the version in Debian 13, in all of its [10 test cases](../../userland/deluser/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** The settings in `/etc/adduser.conf` and `/etc/deluser.conf`, and the backups of `deluser`.

## Usage

```
deluser [OPTION]... USER
deluser [OPTION]... USER GROUP
```

deluser removes USER from the account files, and with two names it takes the user out of the group. [delgroup(8)](delgroup.md) removes a group.

The files change together under the account locks. The home directory is removed after that, and only with `--remove-home`. Root's account stays, and so does a user with running processes.

Backups and the removal of files outside the home directory are refused with status 56.

## Options

- **`--group`**\
  Accepted without effect: the name still names a user, as in adduser 3.152's deluser.

- **`--system`**\
  Remove only a system user, and accept that it does not exist.

- **`--remove-home`**\
  Also remove the user's home directory and mail. If either belongs to another user, or if the home is a file, the user goes, that file stays, and the exit status is 82. The original removes a home and mail of another user. If a home that would be removed is also that of another account, or has another account's home in it, deluser refuses with status 82 and changes nothing. That holds for every name of the directory, also by a link or a bind mount. The original removes it. deluser also refuses, on Linux and Breenix, when a directory from elsewhere, or a file system that is mounted in another place too, is mounted in the home or on it, because its files would go too. In a [chroot(8)](chroot.md), only `/proc` can tell whether a file system has another place outside. Where that does not show the mounts of the whole system, deluser refuses for each home that is a mount point. The root directory is never removed, though the original does: with it as the home, by whatever name, the user goes and the exit status is 82. An empty home counts as missing. Every directory above the home must belong to root, and only root may be able to write to it. Otherwise deluser refuses too, where the original removes the home. A link there is followed if it belongs to root, and below the DIR of `--root` it leads below DIR. If the home or the mail is a link, only the link is removed.

- **`--only-if-empty`**\
  Accepted with `--group`, without effect.

- **`--quiet`**, **`--verbose`**, **`--debug`**\
  Accepted without effect.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`--version`**\
  Show version information and exit.

## Exit status

- **`12`**, **`13`**\
  The user does not exist, or is not a system user as `--system` asks.

- **`41`**, **`42`**, **`43`**\
  The group has members, the user is not a member, or the group is the user's primary group.

- **`51`**, **`53`**\
  The options or names are wrong, or conflict.

- **`54`**, **`55`**\
  Only root may do this, or it would remove root's account.

- **`82`**\
  An account file could not be read or changed, and the files stay as they were. Or the account is gone, but its home directory or its mailbox could not be removed.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so deluser refuses there with status 82, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

[Manual page](../../userland/man/pages/man8/deluser.8) · [All commands](README.md)
