<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/groupadd.8. Do not edit it by hand. -->

# groupadd

Allocate a group.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [6 test cases](../../userland/groupadd/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** New accounts and groups on Linux where `/etc/nsswitch.conf` names a directory, such as `ldap` or `sss`, and the directory is set up. A static build cannot tell for sure that the directory lacks a name or an ID, so it warns and can take one that is used there.

## Usage

```
groupadd [OPTIONS] GROUP
```

The live database requires root. An update takes `.pwd.lock` and the files passwd.lock, shadow.lock, group.lock, and gshadow.lock beside the databases. While another program, such as [vipw(8)](vipw.md), has one of them, groupadd changes nothing and its exit status is 10. A lock file that names a process that is gone is replaced. The next update puts back a set of files that a killed one left in part. The old contents of a file that changes stay beside it with `-` at the end of the name, as [passwd(5)](passwd.5.md) describes.

## Options

- **`-g`**, **`--gid ID`**\
  Select the group ID, which no other group may have without `-o`.

- **`-r`**, **`--system`**\
  Allocate in the system ID range.

- **`-R`**, **`--root DIR`**\
  Resolve account paths under DIR.

- **`-P`**, **`--prefix DIR`**\
  Edit a caller-owned offline database.

- **`-f`**, **`--force`**\
  Accept an existing name or allocate if the ID is taken.

- **`-o`**, **`--non-unique`**\
  Accept a group ID that another group has. This needs `-g`.

- **`-p`**, **`--password HASH`**\
  Set the group password in `/etc/gshadow`, which must exist, to a hash as crypt(3) makes one.

- **`-K`**, **`--key KEY=VALUE`**\
  Use VALUE in place of the setting KEY of `/etc/login.defs`. The option may repeat. The settings are those for the ranges of user, group, and subordinate IDs, `CREATE_HOME`, `HOME_MODE`, UMASK, `USERGROUPS_ENAB`, `PASS_MAX_DAYS`, `PASS_MIN_DAYS`, and `PASS_WARN_AGE`. `MAIL_DIR`, `MAIL_FILE`, `MAX_MEMBERS_PER_GROUP`, `LASTLOG_UID_MAX`, and `FAILLOG_ENAB`, which this version does not use, are refused, as is a name that login.defs(5) does not have.

- **`-U`**, **`--users LIST`**\
  Make the users of the comma-separated LIST the members of the group. Each must exist.

## Files

- **`/var/log/auth.log`**\
  One record for each change of the live accounts, and for each that fails. A missing file is created with mode 0640. If the record cannot be written, groupadd warns, and its exit status is still that of the change.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so groupadd refuses there with status 1, unless `-R` or `-P` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, an ID or a name is taken too if another source of `/etc/nsswitch.conf` has it, such as a directory. If one cannot be asked, groupadd says so in one warning and goes on, so the name or the ID can be another account's too. [id(1)](id.md) says which sources a static program can ask. Where ldap, sss, or nis is set up, it warns about every new name or ID, because nothing tells it for sure that the directory lacks the account. With `-R` or `-P` only the files of that tree count.

[Manual page](../../userland/man/pages/man8/groupadd.8) · [All commands](README.md)
