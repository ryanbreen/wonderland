<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/groupdel.8. Do not edit it by hand. -->

# groupdel

Remove a group without primary users.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [3 test cases](../../userland/groupdel/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
groupdel [OPTIONS] GROUP
```

The live database requires root. An update takes `.pwd.lock` and the files passwd.lock, shadow.lock, group.lock, and gshadow.lock beside the databases. While another program, such as [vipw(8)](vipw.md), has one of them, groupdel changes nothing and its exit status is 10. A lock file that names a process that is gone is replaced. The next update puts back a set of files that a killed one left in part. The old contents of a file that changes stay beside it with `-` at the end of the name, as [passwd(5)](passwd.5.md) describes.

## Options

- **`-f`**, **`--force`**\
  Remove the group even if it is the primary group of a user, whose account then has a group ID without a group.

- **`-R`**, **`--root DIR`**\
  Resolve account paths under DIR.

- **`-P`**, **`--prefix DIR`**\
  Edit a caller-owned offline database.

## Files

- **`/var/log/auth.log`**\
  One record for each change of the live accounts, and for each that fails. A missing file is created with mode 0640. If the file cannot be written, as on a full disk, [syslogd(8)](syslogd.md) gets the record, and groupdel warns. Its exit status is still that of the change.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so groupdel refuses there with status 1, unless `-R` or `-P` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, a group also stays if it is the primary group of an account that another source of `/etc/nsswitch.conf` lists, such as a directory. If one cannot be asked, groupdel changes nothing and ends with an error, unless you give `-f`. [id(1)](id.md) says how each source is asked. A directory, such as ldap, sss, or nis, need not list all of its accounts, so it counts here as one that cannot be asked. With `-R` or `-P` only the files of that tree count.

[Manual page](../../userland/man/pages/man8/groupdel.8) · [All commands](README.md)
