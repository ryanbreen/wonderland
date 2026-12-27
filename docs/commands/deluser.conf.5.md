<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/deluser.conf.5. Do not edit it by hand. -->

# deluser.conf

The settings of deluser and delgroup.

> [!NOTE]
> See [Differences](#differences) for what is missing or different.
>
> **Limits:** A pattern is followed through links up to its first character with a special meaning, and through the links in the directory that it has named by then. With ^/srv/.\*/homes/keep\$ and /srv/a/homes as a link to /data, /data/keep does not stay unless the account's own path goes through that link. Name /data/keep as well.

## Examples

```
# /etc/deluser.conf
REMOVE_HOME = 1
BACKUP = 1
BACKUP_TO = /var/backups/users
```

## Description

The lines of `/etc/deluser.conf` are like those of [adduser.conf(5)](adduser.conf.5.md), and an error stops the command in the same way. deluser and delgroup read that file first, and this one after it, so what is set here counts. Either file can have the settings of the other.

## Differences

The original does not look at `NO_DEL_PATHS` and `EXCLUDE_FSTYPES` for the home and the mail, though its manual page says so of the first. In the original, `REMOVE_HOME` is on with every value but 0 and none at all. So it is on with no, and with "0" or 0 before a blank and a comment, and the home is lost. It also does not know `BACKUP_SUFFIX` in the file, which its manual page has.

## Settings

A setting with 0, no, false, or off, or empty, is off. An option of the command line turns on what is off here. None turns off what is on.

- **`REMOVE_HOME`**\
  Remove the home and the mail of the user, as `--remove-home` does. The default is 0. Only 1, yes, true, and on turn it on. With anything that is neither one of these nor off, deluser gives a warning and removes nothing.

- **`REMOVE_ALL_FILES`**\
  Remove every file that the user owns, as `--remove-all-files` does. The default is 0. What turns it on is the same as for `REMOVE_HOME`.

- **`BACKUP`**\
  First write what these two remove to an archive, as `--backup` does. The default is 0. Anything that is not off turns it on.

- **`BACKUP_TO`**\
  The directory of the archive. The default is the current directory. With `--root` too, it is one of the running system.

- **`BACKUP_SUFFIX`**\
  How to compress it: `.gz`, `.bz2`, `.xz`, `.lzma`, or `.zst`. The default is `.gz`.

- **`NO_DEL_PATHS`**\
  Patterns, with blanks between them. deluser asks them about each file and directory just before it would remove it, whatever option or setting led there. It stays if any path that leads to it matches: its own path, the path that the account has for the home or the mail, what that path becomes with each link on the way, and a path of the pattern itself that goes through a link. A directory that is mounted in several places has all of these paths. They start below the DIR of `--root`. With `^/home/ann/keep$` and `/home` as a link to /data, /data/ann/keep stays.

  With a directory, all that is in it stays, and so does each directory above it. If the file has the setting, that includes the home, the mail, and the crontab of the user: with `^/var$` there, the mail and the crontab stay. With ^/\$, everything stays. deluser says what stays, and the exit status is 0. If a pattern takes too long, so that nobody can tell whether it matches, the file stays with the exit status 82.

  Debian's file shows patterns such as `^/etc\$`, which would protect only a name that ends in a dollar sign. Here each also stands for the pattern without the backslash.

  The default leaves the usual directories at the top alone, so that only `/home`, other directories at the top, and the home and the mail of the user are searched: `^/bin$` `^/boot$` `^/dev$` `^/etc$` `^/lib` ^/media\$ ^/mnt\$ ^/opt\$ `^/proc$` `^/root$` `^/run$` `^/sbin$` ^/srv\$ `^/sys$` `^/tmp$` `^/usr$` `^/var$`

- **`EXCLUDE_FSTYPES`**\
  A pattern for the types of file systems whose files stay. It counts for `--remove-home` too, and for each file by the file system that has it, also for one that is mounted inside of a home. An empty pattern matches every type, so that nothing is removed. If nobody can tell the type, the file stays with the exit status 82. The default is (proc|sysfs|usbfs|devtmpfs|devpts|afs).

- **`ONLY_IF_EMPTY`**\
  Keep a group that has members, as `--only-if-empty` of [delgroup(8)](delgroup.md) does. The default is 0. Anything that is not off turns it on.

## Files

- **`/etc/deluser.conf`**

## Related

[deluser(8)](deluser.md), [delgroup(8)](delgroup.md), [adduser.conf(5)](adduser.conf.5.md)

[Manual page](../../userland/man/pages/man5/deluser.conf.5) · [All commands](README.md)
