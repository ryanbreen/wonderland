<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/groupmod.8. Do not edit it by hand. -->

# groupmod

Rename a group or change its numeric ID.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [5 test cases](../../userland/groupmod/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
groupmod [OPTIONS] GROUP
```

The live database requires root. An update takes `.pwd.lock` and the files passwd.lock, shadow.lock, group.lock, and gshadow.lock beside the databases. While another program, such as [vipw(8)](vipw.md), has one of them, groupmod changes nothing and its exit status is 10. A lock file that names a process that is gone is replaced. The next update puts back a set of files that a killed one left in part. The old contents of a file that changes stay beside it with `-` at the end of the name, as [passwd(5)](passwd.5.md) describes.

## Options

- **`-n`**, **`--new-name NAME`**\
  Set the new group name.

- **`-g`**, **`--gid ID`**\
  Change the group ID to one that no other group has, unless `-o` is given. The primary group of the group's users changes with it, and the group of their files does not.

- **`-R`**, **`--root DIR`**\
  Resolve account paths under DIR.

- **`-P`**, **`--prefix DIR`**\
  Edit a caller-owned offline database.

- **`-o`**, **`--non-unique`**\
  Accept a group ID that another group has. This needs `-g`.

- **`-p`**, **`--password HASH`**\
  Set the group password in `/etc/gshadow`, which must exist, to a hash as crypt(3) makes one.

- **`-U`**, **`--users LIST`**\
  Make the users of the comma-separated LIST the members of the group. Each must exist.

- **`-a`**, **`--append`**\
  Add the users of `-U`, and keep the present members. Without `-U` this does nothing, as in the original.

## Files

- **`/var/log/auth.log`**\
  One record for each change of the live accounts, and for each that fails. A missing file is created with mode 0640. If the record cannot be written, groupmod warns, and its exit status is still that of the change.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so groupmod refuses there with status 1, unless `-R` or `-P` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, an ID or a name is taken too if another source of `/etc/nsswitch.conf` has it, such as a directory. If one cannot be asked, groupmod changes nothing and ends with an error, because the name or the ID could be another account's. [id(1)](id.md) says which sources a static program can ask. It gives no group a new name or ID where ldap, sss, or nis is named, because nothing tells it for sure that the directory lacks the account. With `-R` or `-P` only the files of that tree count.

[Manual page](../../userland/man/pages/man8/groupmod.8) · [All commands](README.md)
