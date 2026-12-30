<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/deluser.8. Do not edit it by hand. -->

# deluser

Remove a user, or take one out of a group.

Compared with **adduser 3.152**, the version in Debian 13, in all of its [10 test cases](../../userland/deluser/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Limits](#limits) · [Files](#files) · [Where it works](#where-it-works) · [Related](#related)

## Examples

```sh
deluser --remove-home --backup-to /var/backups ann
```

## Usage

```
deluser [OPTION]... USER
deluser [OPTION]... USER GROUP
```

deluser removes USER from the account files, and with two names it takes the user out of the group. [delgroup(8)](delgroup.md) removes a group.

The files change together under the account locks. The home directory and other files are removed after that, and only with `--remove-home` or `--remove-all-files`. Root's account stays, and so does a user with running processes.

The user's crontab goes with the account, so that a later user of the same name does not get it. In an offline tree, a link on the way to it leads below DIR. It stays if `NO_DEL_PATHS` or `EXCLUDE_FSTYPES` protects it, and with status 82 if nobody can tell whether they do.

At the end deluser runs `/usr/local/sbin/deluser.local` if that is a program, with the name, the user ID, the group ID, and the home as arguments, but not for an offline tree. If the program fails, the exit status is 82.

[deluser.conf(5)](deluser.conf.5.md) has the defaults of the options below.

## Options

- **`--group`**\
  Accepted without effect: the name still names a user, as in adduser 3.152's deluser.

- **`--system`**\
  Remove only a system user, and accept that it does not exist.

- **`--remove-home`**\
  Also remove the user's home directory and mail, except what `NO_DEL_PATHS` and `EXCLUDE_FSTYPES` in [deluser.conf(5)](deluser.conf.5.md) protect. The files are looked for while the account is there. One that comes later stays, with status 82, and so does one that changes after that, or that a program saves in the place of an old one, which the original removes. If either belongs to another user, or if the home is a file, the user goes, that file stays, and the exit status is 82. The original removes a home and mail of another user. If a home that would be removed is also that of another account, or has another account's home in it, deluser refuses with status 82 and changes nothing. That holds for every name of the directory, also by a link or a bind mount. The original removes it. deluser also refuses, on Linux and Breenix, when a directory from elsewhere, or a file system that is mounted in another place too, is mounted in the home or on it, because its files would go too. In a [chroot(8)](chroot.md), only `/proc` can tell whether a file system has another place outside. Where that does not show the mounts of the whole system, as in a container with processes of its own, deluser refuses for each home that is a mount point. The root directory is never removed, though the original does: with it as the home, by whatever name, the user goes and the exit status is 82. An empty home counts as missing. Every directory above the home must belong to root, and only root may be able to write to it. Otherwise deluser refuses too, where the original removes the home. A link there is followed if it belongs to root, and below the DIR of `--root` it leads below DIR. If the home or the mail is a link, only the link is removed.

- **`--remove-all-files`**\
  Remove every file that the user owns, the home and the mail among them, and each directory of theirs that is empty by then. What others have in the user's directories stays. What `NO_DEL_PATHS` and `EXCLUDE_FSTYPES` in [deluser.conf(5)](deluser.conf.5.md) protect stays too, and by default that is nearly all directories at the top except `/home`. A directory that cannot be searched stays, with status 82. Links are not followed. The files are looked for while the account is there, and removed once it is gone. One that changed in between stays, with status 82. The files tell only the user ID. So if another account has the same one, deluser refuses with status 82 and changes nothing, where the original removes the files of both. It refuses in the same way for a home that is shared, as described above. A home or a mailbox that is another user's stays, with status 82. If a directory of the user got a new file meanwhile, both stay, with the same status.

- **`--backup`**\
  With `--remove-home` or `--remove-all-files`, or the setting for one, first write all that goes to USER.tar.gz in the current directory, which only root can read. The names in it start below the root directory. If the archive cannot be written, or a file with its name is there, deluser stops with status 82 and nothing changes. Only what is in the archive is removed: a file that is new, or that changed after the files were looked for, stays, and the status is 82. `TAR_OPTIONS` and other variables of the caller do not count. The original replaces an earlier backup, and leaves the directories and their rights out.

- **`--backup-to DIR`**\
  The same, in this directory. It may not be one that goes.

- **`--backup-suffix SUFFIX`**\
  Compress the backup in the way that this ending stands for: `.gz`, `.bz2`, `.xz`, `.lzma`, or `.zst`, with or without the period. With another one, or without the program for it, deluser says so and uses `.gz`.

- **`--only-if-empty`**\
  Accepted without effect.

- **`--conf FILE`**\
  Read the settings from this file and not from `/etc/adduser.conf` and `/etc/deluser.conf`. Only the last `--conf` counts.

- **`-q`**, **`--quiet`**\
  Print warnings and errors only, which is the default.

- **`--verbose`**, **`--debug`**\
  Say on standard output what is done as well. The two show the same.

- **`--stdoutmsglevel LEVEL`**, **`--stderrmsglevel LEVEL`**, **`--logmsglevel LEVEL`**\
  The least level of the messages that go to standard output, standard error, or the system log: trace, debug, info, warn, err, or fatal. See [adduser.conf(5)](adduser.conf.5.md).

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`-v`**, **`--version`**\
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

- **`72`**\
  A configuration file cannot be read, or is not valid.

- **`81`**\
  [tar(1)](tar.md) is not there.

- **`82`**\
  An account file could not be read or changed, and the files stay as they were. Or the account is gone, but its home directory, its mailbox, or another file could not be removed, or nobody can tell whether it is protected.

## Limits

`--no-preserve-root` is refused, so no option removes root's account. The original's message for it names that option, and so does this one. With `--remove-all-files`, files of a user who has the same ID only in another place, such as a container, go as well, as with the original.

On Linux, the accounts of other sources of `/etc/nsswitch.conf` count too, such as those of a directory: a group that is the primary one of such an account stays, and a home or a user ID that it shares makes `--remove-home` or `--remove-all-files` refuse. An account there that has the same name, but another user ID, primary group, or home, is another account. One that has all of them in common counts as the one to remove. If a source cannot be asked, the group stays with a warning, and those two options refuse with status 82 and change nothing. But if the home does not exist, the user goes with `--remove-home`, with status 0. [id(1)](id.md) says how each source is asked. A directory, such as ldap, sss, or nis, need not list all of its accounts, so it counts here as one that cannot be asked. There, use deluser alone, and remove the files yourself. With `--root` only the files of that tree count.

## Files

- **`/etc/deluser.conf`**

- **`/etc/adduser.conf`**

- **`/usr/local/sbin/deluser.local`**

## Where it works

On macOS the accounts are not in `/etc/passwd`, so deluser refuses there with status 82, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD deluser changes `/etc/master.passwd`, and pwd\_mkdb(8) makes the databases of it. [passwd(1)](passwd.md) says more under [Where it works](#where-it-works). The tables of cron are in `/var/cron/tabs` there.

## Related

[deluser.conf(5)](deluser.conf.5.md), [delgroup(8)](delgroup.md), [adduser(8)](adduser.md), [userdel(8)](userdel.md)

[Manual page](../../userland/man/pages/man8/deluser.8) · [All commands](README.md)
