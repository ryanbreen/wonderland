<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/deluser.conf.5. Do not edit it by hand. -->

# deluser.conf

The settings of deluser and delgroup.

> [!NOTE]
> **Differences:** The original does not look at `NO_DEL_PATHS` for the home and the mail, though its manual page says so. Here they count when the file has the setting. It also does not know `BACKUP_SUFFIX` in the file, which its manual page has.

## Examples

```
# /etc/deluser.conf
REMOVE_HOME = 1
BACKUP = 1
BACKUP_TO = /var/backups/users
```

## Description

The lines of `/etc/deluser.conf` are like those of [adduser.conf(5)](adduser.conf.5.md), and an error stops the command in the same way. deluser and delgroup read that file first, and this one after it, so what is set here counts. Either file can have the settings of the other.

## Settings

A setting with 0, or empty, is off, and with anything else it is on. An option of the command line turns on what is off here. None turns off what is on.

- **`REMOVE_HOME`**\
  Remove the home and the mail of the user, as `--remove-home` does. The default is 0.

- **`REMOVE_ALL_FILES`**\
  Remove every file that the user owns, as `--remove-all-files` does. The default is 0.

- **`BACKUP`**\
  First write what these two remove to an archive, as `--backup` does. The default is 0.

- **`BACKUP_TO`**\
  The directory of the archive. The default is the current directory.

- **`BACKUP_SUFFIX`**\
  How to compress it: `.gz`, `.bz2`, `.xz`, `.lzma`, or `.zst`. The default is `.gz`.

- **`NO_DEL_PATHS`**\
  Patterns, with blanks between them. What has a path that one of them matches stays, with all that is in it, and deluser says so. The default leaves the usual directories at the top alone, so that only `/home`, other directories at the top, and the home and the mail of the user are searched: `^/bin$` `^/boot$` `^/dev$` `^/etc$` `^/lib` ^/media\$ ^/mnt\$ ^/opt\$ `^/proc$` `^/root$` `^/run$` `^/sbin$` ^/srv\$ `^/sys$` `^/tmp$` `^/usr$` `^/var$`

- **`EXCLUDE_FSTYPES`**\
  A pattern for the kinds of file systems that `--remove-all-files` does not search. The default is (proc|sysfs|usbfs|devtmpfs|devpts|afs).

- **`ONLY_IF_EMPTY`**\
  Keep a group that has members, as `--only-if-empty` of [delgroup(8)](delgroup.md) does. The default is 0.

## Files

- **`/etc/deluser.conf`**

## Related

[deluser(8)](deluser.md), [delgroup(8)](delgroup.md), [adduser.conf(5)](adduser.conf.5.md)

[Manual page](../../userland/man/pages/man5/deluser.conf.5) · [All commands](README.md)
