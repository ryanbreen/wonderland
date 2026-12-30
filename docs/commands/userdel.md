<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/userdel.8. Do not edit it by hand. -->

# userdel

Remove an account and its memberships.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [4 test cases](../../userland/userdel/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
userdel [OPTIONS] LOGIN
```

The live database requires root. An update takes `.pwd.lock` and the files passwd.lock, shadow.lock, group.lock, and gshadow.lock beside the databases. While another program, such as [vipw(8)](vipw.md), has one of them, userdel changes nothing and its exit status is 1, or 10 for a group file. A lock file that names a process that is gone is replaced. A change to `/etc/subuid` or `/etc/subgid` takes subuid.lock or subgid.lock too, and userdel changes nothing while another program has it. The exit status is then 16 or 18. The next update puts back a set of files, those two among them, that a killed one left in part. The old contents of a file that changes stay beside it with `-` at the end of the name, as [passwd(5)](passwd.5.md) describes. root stays, and so does the only account with the user ID 0. The files of another user stay too, even with force.

## Options

- **`-r`**, **`--remove`**\
  Remove the home and the mail spool, once the account is gone. If either belongs to another user, or if the home is a file or a link, the account goes, that file stays, and the exit status is 12. If a home that would be removed is also that of another account, or has another account's home in it, userdel refuses and changes nothing. That holds for every name of the directory, also by a link or a bind mount. The original removes it. userdel also refuses, on Linux and Breenix, when a directory from elsewhere, or a file system that is mounted in another place too, is mounted in the home or on it, because its files would go too, as with the original. When the home is a whole file system of its own, which has no other place, that is emptied, its mount point stays, and the exit status is 12. In a [chroot(8)](chroot.md), only `/proc` can tell whether it has another place outside. Where that does not show the mounts of the whole system, as in a container with processes of its own, userdel refuses. The root directory is never removed: with it as the home, by whatever name, the account goes and the exit status is 12. An empty home counts as missing. Every directory above the home must belong to root, and only root may be able to write to it. Otherwise userdel refuses too, where the original removes the home. A link there is followed if it belongs to root, and below the DIR of `-R` and `-P` it leads below DIR. If the mail spool is a link, only the link is removed, and only if the user owns what it leads to. Otherwise it stays, and the exit status is 12.

- **`-f`**, **`--force`**\
  Allow removal despite a running process, which userdel then only names. That is so for every second account with the user ID 0, because of process 1. Without this userdel refuses with status 8. The group of the user's name goes too, even if it is the primary group of another account. With `-r` the original then also removes a home and a mail spool of another user. This userdel does not.

- **`-R`**, **`--root DIR`**\
  Resolve account paths under DIR.

- **`-P`**, **`--prefix DIR`**\
  Edit a caller-owned offline database.

## Limits

`-Z` (`--selinux-user`) is refused, because there is no SELinux.

The group of the user's name stays, with a warning, if it is not the primary group of the user, if it has other members, or if it is the primary group of another account.

An account that two sources of `/etc/nsswitch.conf` list with the same name, user ID, primary group, and home is one person, so `-r` removes that home as asked, although the other source goes on listing the account.

A process whose first thread has ended while others go on still runs, and stops the removal without `-f`. The original removes the account then.

## Files

- **`/etc/subuid`**, **`/etc/subgid`**\
  The subordinate IDs, of which every range of the user is removed.

- **`/var/log/auth.log`**\
  One record for each change of the live accounts, and for each that fails. A missing file is created with mode 0640. If the file cannot be written, as on a full disk, [syslogd(8)](syslogd.md) gets the record, and userdel warns. Its exit status is still that of the change.

## Exit status

- **`12`**\
  The account is gone, but not all of its home or its mailbox, for example because the home is a mount point or the root directory.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so userdel refuses there with status 1, unless `-R` or `-P` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, a group also stays if it is the primary group of an account that another source of `/etc/nsswitch.conf` lists, such as a directory, and `-r` refuses a home that such an account shares, also with `-f`. An account there that has the same name, but another user ID, primary group, or home, is another account.

If a source cannot be asked, the account goes, and the group stays with a warning. With `-r` userdel then changes nothing and ends with an error if there is a home to remove. If the home does not exist, the account goes with `-r` too, with status 0. `-f` removes the group all the same, and the home too if no source that answered has an account that shares it. [id(1)](id.md) says how each source is asked. A directory, such as ldap, sss, or nis, need not list all of its accounts, so it counts here as one that cannot be asked. With `-R` or `-P` only the files of that tree count.

On FreeBSD userdel changes `/etc/master.passwd`, and pwd\_mkdb(8) makes the databases of it. [passwd(1)](passwd.md) says more under [Where it works](#where-it-works).

[Manual page](../../userland/man/pages/man8/userdel.8) · [All commands](README.md)
