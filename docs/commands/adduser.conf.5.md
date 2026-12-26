<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/adduser.conf.5. Do not edit it by hand. -->

# adduser.conf

The settings of adduser, addgroup, deluser, and delgroup.

> [!NOTE]
> See [Differences](#differences) for what is missing or different.

**On this page:** [Examples](#examples) · [Description](#description) · [Differences](#differences) · [Ids](#ids) · [Groups](#groups) · [Homes](#homes) · [Users](#users) · [Messages](#messages) · [Pools](#pools) · [Files](#files) · [Related](#related)

## Examples

```
# /etc/adduser.conf
DHOME = "/srv/home"
FIRST_UID = 2000
DIR_MODE = 0750
EXTRA_GROUPS = "audio video"
ADD_EXTRA_GROUPS = 1
UID_POOL = /etc/adduser-pool.conf
```

## Description

Each line of `/etc/adduser.conf` has a name, an equals sign, and a value. The case of the name does not matter, and blanks around the equals sign do not count. The value can be in single or double quotation marks, with a comment behind them. Without them, a number sign starts a comment, also without a blank before it, and blanks at the end do not count. So a value that has only a comment is empty. A line that starts with a number sign is a comment. Of two lines with the same name, the last one counts. Without the file, every setting has its default.

A line that is not understood, a name that is not known, or a number or a pattern that is not valid stops the command with status 72 before it changes anything.

[deluser(8)](deluser.md) and [delgroup(8)](delgroup.md) read this file and then [deluser.conf(5)](deluser.conf.5.md).

## Differences

The patterns are those of [grep(1)](grep.md) with `-P`. The original drops the rest of a value from a character such as ! or a comma on, so it cannot have some patterns, also in quotation marks. A blank before a comment or at the end of the line stays in its value, which then keeps its quotation marks too. A value in single quotation marks is empty.

The original does nothing without the file, or with a `--conf` that names no file.

With `USERGROUPS=no` and a group of all users that does not exist, the original takes the group users. Here adduser stops with status 12.

The message levels of the file have no effect in the original, though its manual page names them. Those of the command line have.

## Ids

- **`FIRST_UID`**, **`LAST_UID`**\
  The user IDs to choose from for an ordinary user. The defaults are 1000 and 59999. The group of the user's own gets the same ID.

- **`FIRST_GID`**, **`LAST_GID`**\
  The group IDs to choose from for an ordinary group. The defaults are 1000 and 59999.

- **`FIRST_SYSTEM_UID`**, **`LAST_SYSTEM_UID`**, **`FIRST_SYSTEM_GID`**, **`LAST_SYSTEM_GID`**\
  The same for system users and system groups. The defaults are 100 and 999. A user or a group with an ID in this range counts as one of the system for `--system`.

- **`UID_POOL`**, **`GID_POOL`**\
  A file, or a directory with files whose names end in `.conf`, that has IDs for names. See [Pools](#pools). The default is none. With `--root` DIR, the path starts below DIR, also one without a slash in front, and links lead below DIR. Otherwise one without a slash starts at the current directory, as in the original.

- **`RESERVE_UID_POOL`**, **`RESERVE_GID_POOL`**\
  With no, an ID that a pool has for a name can also go to another name. The default is yes: it cannot.

## Groups

- **`USERGROUPS`**\
  With yes, the default, each ordinary user gets a group of their own as primary group, and is put into the group of all users as well. Otherwise the group of all users is the primary group.

- **`USERS_GROUP`**, **`USERS_GID`**\
  The group of all users, by its name or by its ID. The default is users. With an ID of `-1` there is none. If the file has both, adduser stops with status 52.

- **`ADD_EXTRA_GROUPS`**\
  Anything but 0, no, false, off, or an empty value puts each new ordinary user into the groups of `EXTRA_GROUPS` too, as `--add-extra-groups` does. The default is 0.

- **`EXTRA_GROUPS`**\
  The names of these groups, with blanks between them. The default is users.

## Homes

- **`DHOME`**\
  The directory that gets the homes. The default is `/home`.

- **`GROUPHOMES`**, **`LETTERHOMES`**\
  With yes, there is a directory with the name of the primary group, or with the first letter of the user's name, between DHOME and the home. With both, the group comes first. The default is no.

- **`DIR_MODE`**, **`SYS_DIR_MODE`**\
  The rights of a new home of an ordinary user and of a system user, as an octal number. The defaults are 0700 and 0755. A value that is no octal number stands for 0700.

- **`SETGID_HOME`**\
  With yes, the home of an ordinary user also gets the set-group-ID bit. The default is no.

- **`SKEL`**\
  The directory whose files a new home gets. The default is `/etc/skel`, with `/usr/etc/skel` for what is not in it. Empty means none. A directory that the file names has to be there.

- **`SKEL_IGNORE_REGEX`**\
  What has a name that this pattern matches is not copied. The names start with ./ and the skeleton directory. The default is (.(dpkg|ucf)-(old|new|dist)\$).

## Users

- **`DSHELL`**\
  The login shell of an ordinary user. The default is `/bin/bash`, and `/bin/bsh` on Breenix.

- **`NAME_REGEX`**, **`SYS_NAME_REGEX`**\
  The pattern that the name of an ordinary user or group, and of a system one, has to match, unless `--allow-bad-names` is given. The defaults are `^[a-zA-Z][a-zA-Z0-9_-]*\$?$` and `^[a-zA-Z_][a-zA-Z0-9_-]*\$?$`. What [useradd(8)](useradd.md) refuses is refused in any case.

- **`QUOTAUSER`**\
  After a new ordinary user is there, run edquota `-p` with this user to copy the disk quotas. The default is none. For an offline tree it does not run.

## Messages

- **`STDOUTMSGLEVEL`**, **`STDERRMSGLEVEL`**, **`LOGMSGLEVEL`**\
  The least level of the messages that go to standard output, to standard error, and to the system log: trace, debug, info, warn, err, or fatal. The defaults are warn, warn, and info. What goes to standard error does not go to standard output as well. An error always goes to standard error.

## Pools

Each line of a pool file has a name, a colon, and an ID. Three more fields can follow, each after a colon: the comment, the home, and the login shell. Empty lines, and lines that start with a number sign, do not count. A line without a name and a number is left out with a warning. The same name twice stops the command with status 74.

A new user or group whose name is there gets that ID, and the user also the other fields. The group that `--system` `--group` makes for a user gets the one of `GID_POOL`. That of an ordinary user has the ID of the user. The options of the command line come first. A user with a comment there is not asked for one.

## Files

- **`/etc/adduser.conf`**

## Related

[adduser(8)](adduser.md), [addgroup(8)](addgroup.md), [deluser.conf(5)](deluser.conf.5.md)

[Manual page](../../userland/man/pages/man5/adduser.conf.5) · [All commands](README.md)
