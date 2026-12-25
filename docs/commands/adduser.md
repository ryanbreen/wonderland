<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/adduser.8. Do not edit it by hand. -->

# adduser

Create a local user or group, or enroll an existing user.

Compared with **adduser 3.152**, the version in Debian 13, in all of its [3 test cases](../../userland/adduser/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** The settings in `/etc/adduser.conf` and `/etc/deluser.conf`, and the backups of `deluser`.

## Usage

```
adduser [OPTIONS] NAME [GROUP]
```

Service accounts default to /nonexistent and `/usr/sbin/nologin`. With two names, enroll the user in the group. Ordinary accounts ask for a password unless disabled, and get the login shell `/bin/bash` `(/bin/bsh` on Breenix). Without a terminal on standard input, the password is read from there, twice, one line each. After two that differ, or none, adduser asks whether to try again.

Without `--comment` and `--gecos`, adduser then asks an ordinary account's full name, room number, work phone, home phone, and other information, as [chfn(1)](chfn.md) does, and whether the answers are right. It asks again after an n, or when an answer cannot stand in the account files.

A name starts with a letter and has letters, digits, underscores, and hyphens, with a dollar sign at most at the end. The name of a service may also start with an underscore.

Nothing changes before all questions have their answers. If no password is given, there is no account, no home, and no mailbox, the count of failed logins stays, and adduser returns 61, which in the original's manual stands for an adduser that stopped and took back its changes. The original leaves an account without a password then, and returns 0.

adduser has no configuration file: `/etc/adduser.conf` is not read, and no program runs afterwards. Only a process without elevated IDs may select an offline tree.

## Options

- **`--system`**\
  Create a locked service account.

- **`--group`**\
  Create a group or give a service its own group. Only one of `--group`, `--ingroup`, and `--gid` can be given.

- **`--home DIR`**\
  Choose a home path. A directory that is there already stays as it is, with a warning, and gets no files.

- **`--shell PATH`**\
  Choose the login shell.

- **`--disabled-password`**\
  Leave password authentication locked.

- **`--disabled-login`**\
  The same, with the login shell `/usr/sbin/nologin`.

- **`--no-create-home`**\
  Skip directory creation.

- **`--comment TEXT`**, **`--gecos TEXT`**\
  Set the public profile.

- **`--ingroup GROUP`**\
  Select an existing primary group.

- **`--uid ID`**\
  Choose a user ID.

- **`--firstuid ID`**, **`--lastuid ID`**\
  Choose the user ID in this range. The defaults are 1000 to 59999, and 100 to 999 for a service.

- **`--allow-bad-names`**, **`--force-badname`**\
  Permit periods, and a digit or an underscore in front, also.

- **`--allow-all-names`**\
  The same. A name with any other character cannot be in the account files. The original tries it, and then [groupadd(8)](groupadd.md) refuses it.

- **`--add-extra-groups`**\
  Add the user to the extra groups. Without a configuration file that is the group users, and every new user is in it already, so this only says so.

- **`--quiet`**\
  Print warnings and errors only, as is always done.

- **`--gid ID`**\
  Choose the primary group by its ID.

- **`-h`**, **`--help`**\
  Show usage.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

## Exit status

- **`11`**\
  The user or the group exists.

- **`12`**\
  A group or a user that the command names does not exist.

- **`13`**\
  The user exists, and is not a service as `--system` asks, or a service cannot have the `--uid` because another account has it.

- **`21`**, **`22`**\
  The group ID is in use, or no ID is free.

- **`31`**, **`32`**\
  The name is not valid, or the home directory is not an absolute path.

- **`51`**\
  An option is not known, or the number of names is wrong.

- **`53`**\
  Two options that exclude each other.

- **`82`**\
  The `--uid` of an ordinary user is in use.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so adduser refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

[Manual page](../../userland/man/pages/man8/adduser.8) · [All commands](README.md)
