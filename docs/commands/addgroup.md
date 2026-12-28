<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/addgroup.8. Do not edit it by hand. -->

# addgroup

Create a group.

Compared with **adduser 3.152**, the version in Debian 13, in all of its [5 test cases](../../userland/addgroup/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** New accounts and groups on Linux where `/etc/nsswitch.conf` names a directory, such as `ldap` or `sss`, and the directory is set up. A static build cannot tell for sure that the directory lacks a name or an ID, so it warns and can take one that is used there.

## Examples

```sh
addgroup --gid 1500 printers
```

## Usage

```
addgroup [OPTION]... GROUP
```

addgroup adds GROUP to the group files with the next free ID. A regular group gets an ID from 1000, and a system group one from 100 to 999. [adduser.conf(5)](adduser.conf.5.md) can set other ranges, and an ID for a name.

## Options

- **`--system`**\
  Create a system group, or accept an existing one.

- **`--gid ID`**\
  Use this group ID.

- **`--firstgid ID`**\
  Choose a free ID from here.

- **`--lastgid ID`**\
  Up to here.

- **`--allow-bad-names`**, **`--allow-all-names`**\
  Permit names that `NAME_REGEX` does not, such as those with a period, or with a digit or an underscore in front. A name with any other character cannot be in the account files.

- **`--conf FILE`**\
  Read the settings from this file and not from `/etc/adduser.conf`. Only the last `--conf` counts.

- **`-q`**, **`--quiet`**\
  Print warnings and errors only, which is the default.

- **`--verbose`**, **`--debug`**\
  Say on standard output what is done as well. The two show the same.

- **`--stdoutmsglevel LEVEL`**, **`--stderrmsglevel LEVEL`**, **`--logmsglevel LEVEL`**\
  The least level of the messages that go to standard output, standard error, or the system log: trace, debug, info, warn, err, or fatal. See [adduser.conf(5)](adduser.conf.5.md).

- **`--group`**, **`--home DIR`**, **`--shell PATH`**, **`--uid ID`**, **`--comment TEXT`**, **`--no-create-home`**, **`--disabled-password`**, **`--disabled-login`**\
  Accepted without effect.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`-v`**, **`--version`**\
  Show version information and exit.

## Exit status

- **`11`**, **`13`**\
  The group exists, or is not a system group as `--system` asks.

- **`21`**, **`22`**\
  The ID is in use, or no ID is free.

- **`31`**, **`51`**, **`54`**\
  The name is not valid, the options are wrong, or the caller is not root.

- **`72`**, **`73`**, **`74`**\
  A configuration file or a pool file cannot be read, or is not valid.

- **`82`**\
  An account file could not be read or changed.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so addgroup refuses there with status 82, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, an ID or a name is taken too if another source of `/etc/nsswitch.conf` has it, such as a directory. If one cannot be asked, addgroup says so in one warning and goes on, so the name or the ID can be another account's too. [id(1)](id.md) says which sources a static program can ask. Where ldap, sss, or nis is set up, it warns about every new name or ID, because nothing tells it for sure that the directory lacks the account. With `-R` only the files of that tree count.

## Related

[adduser.conf(5)](adduser.conf.5.md), [adduser(8)](adduser.md), [delgroup(8)](delgroup.md)

[Manual page](../../userland/man/pages/man8/addgroup.8) · [All commands](README.md)
