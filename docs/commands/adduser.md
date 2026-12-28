<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/adduser.8. Do not edit it by hand. -->

# adduser

Create a local user or group, or enroll an existing user.

Compared with **adduser 3.152**, the version in Debian 13, in all of its [3 test cases](../../userland/adduser/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** New accounts and groups on Linux where `/etc/nsswitch.conf` names a directory, such as `ldap` or `sss`, and the directory is set up. A static build cannot tell for sure that the directory lacks a name or an ID, so it warns and can take one that is used there. [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Exit status](#exit-status) · [Files](#files) · [Where it works](#where-it-works) · [Related](#related)

## Examples

A user who logs in with a key only, and a service with a home of its own:

```sh
adduser --disabled-password --comment "Ann Demo" ann
adduser --system --group --home /srv/mail mailer
```

## Usage

```
adduser [OPTIONS] USER
adduser --group [OPTIONS] GROUP
adduser [OPTIONS] USER GROUP
```

Service accounts default to /nonexistent and `/usr/sbin/nologin`. With two names, enroll the user in the group. Ordinary accounts ask for a password unless disabled, and get a group of their own, a home below `/home`, and the login shell `/bin/bash` (`/bin/bsh` on Breenix). What is chosen here is set in [adduser.conf(5)](adduser.conf.5.md). Without a terminal on standard input, the password is read from there, twice, one line each. After two that differ, or none, adduser asks whether to try again.

Without `--comment` and `--gecos`, adduser then asks an ordinary account's full name, room number, work phone, home phone, and other information, as [chfn(1)](chfn.md) does, and whether the answers are right. It asks again after an n, or when an answer cannot stand in the account files.

By default, a name starts with a letter and has letters, digits, underscores, and hyphens, with a dollar sign at most at the end. The name of a service may also start with an underscore.

Nothing changes before all questions have their answers. If no password is given, there is no account, no home, and no mailbox, the count of failed logins stays, and adduser returns 61, which in the original's manual stands for an adduser that stopped and took back its changes. The original leaves an account without a password then, and returns 0.

When an ordinary user is there, and the locks are free again, adduser runs `/usr/local/sbin/adduser.local` if that is a program, with the name, the user ID, the group ID, and the home as arguments. It does so for the accounts of the running system only. If the program fails, the exit status is 82, and the user stays. The program does not get `BASH_ENV`, CDPATH, ENV, and IFS, and its PATH is `/bin:/usr/bin:/sbin:/usr/sbin`.

Only a process without elevated IDs may select an offline tree.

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
  Choose the user ID in this range. The defaults are 1000 to 59999, and 100 to 999 for a service. For an ordinary user the same number has to be free as a group ID too, unless `--ingroup` is given. That is so with `--gid` as well, as in the original.

- **`--firstgid ID`**, **`--lastgid ID`**\
  The same for the ID of a new group. The group of an ordinary user gets the ID of the user.

- **`--allow-bad-names`**, **`--allow-badname`**, **`--force-badname`**\
  Permit names that `NAME_REGEX` does not, such as those with a period, or with a digit or an underscore in front.

- **`--allow-all-names`**\
  The same. A name with any other character cannot be in the account files. The original tries it, and then [groupadd(8)](groupadd.md) refuses it.

- **`--add-extra-groups`**, **`--add_extra_groups`**\
  Add the user to the groups of `EXTRA_GROUPS` too. Without a setting that is the group users, and every new user is in it already, so this only says so.

- **`--conf FILE`**\
  Read the settings from this file and not from `/etc/adduser.conf`. Only the last `--conf` counts.

- **`-q`**, **`--quiet`**\
  Print warnings and errors only, which is the default.

- **`--verbose`**, **`--debug`**\
  Say on standard output what is done as well. The two show the same.

- **`--stdoutmsglevel LEVEL`**, **`--stderrmsglevel LEVEL`**, **`--logmsglevel LEVEL`**\
  The least level of the messages that go to standard output, standard error, or the system log: trace, debug, info, warn, err, or fatal. See [adduser.conf(5)](adduser.conf.5.md).

- **`--gid ID`**\
  Choose the primary group by its ID, or the ID of a new group.

- **`-h`**, **`--help`**\
  Show usage.

- **`-v`**, **`--version`**\
  Show version information.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

## Limits

The lines that the original's `--debug` has about its own functions, and those of the programs that it runs, such as "usermod: no changes", are not there. A long option needs two hyphens and small letters, where the original also takes `-home` and `--HOME`.

A new password is stored as a SHA-512 hash, where Debian's has yescrypt. `ENCRYPT_METHOD` in login.defs(5) has no effect.

If the primary group is the group users, the original lists the user in it as a member too. Here the primary group is enough.

## Exit status

- **`1`**\
  An account file could not be read or changed, for example because another program has its lock.

- **`11`**\
  The user or the group exists.

- **`12`**\
  A group or a user that the command names does not exist.

- **`13`**\
  The user exists, and is not a service as `--system` asks, or a service cannot have the `--uid` because another account has it.

- **`21`**, **`22`**\
  The group ID is in use, or no ID is free.

- **`23`**\
  There is no group for the user: USERGROUPS is no, and `USERS_GID` is `-1`.

- **`31`**, **`32`**\
  The name is not valid, or the home directory is not an absolute path.

- **`51`**\
  An option is not known, or the number of names is wrong.

- **`52`**, **`53`**\
  Two settings or two options that exclude each other.

- **`72`**, **`73`**, **`74`**\
  A configuration file or a pool file cannot be read, or is not valid.

- **`75`**\
  The directory of SKEL does not exist.

- **`81`**, **`82`**\
  A program that has to run does not exist or failed, or the `--uid` of an ordinary user is in use.

## Files

- **`/etc/adduser.conf`**

- **`/usr/local/sbin/adduser.local`**

## Where it works

On macOS the accounts are not in `/etc/passwd`, so adduser refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, an ID or a name is taken too if another source of `/etc/nsswitch.conf` has it, such as a directory. If one cannot be asked, adduser says so in one warning and goes on, so the name or the ID can be another account's too. [id(1)](id.md) says which sources a static program can ask. Where ldap, sss, or nis is set up, it warns about every new name or ID, because nothing tells it for sure that the directory lacks the account. With `-R` only the files of that tree count.

## Related

[adduser.conf(5)](adduser.conf.5.md), [addgroup(8)](addgroup.md), [deluser(8)](deluser.md), [useradd(8)](useradd.md)

[Manual page](../../userland/man/pages/man8/adduser.8) · [All commands](README.md)
