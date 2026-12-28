<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/delgroup.8. Do not edit it by hand. -->

# delgroup

Remove a group.

Compared with **adduser 3.152**, the version in Debian 13, in all of its [4 test cases](../../userland/delgroup/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

```sh
delgroup --only-if-empty printers
```

## Usage

```
delgroup [OPTION]... GROUP
delgroup [OPTION]... USER GROUP
```

delgroup removes GROUP from the group files, or USER from the group. The exit values are those of [deluser(8)](deluser.md).

## Options

- **`--system`**\
  Remove only a system group, and accept that it does not exist.

- **`--only-if-empty`**\
  Keep a group that has members. `ONLY_IF_EMPTY` in [deluser.conf(5)](deluser.conf.5.md) does that too.

- **`--conf FILE`**\
  Read the settings from this file and not from `/etc/adduser.conf` and `/etc/deluser.conf`. Only the last `--conf` counts.

- **`-q`**, **`--quiet`**\
  Print warnings and errors only, which is the default.

- **`--verbose`**, **`--debug`**\
  Say on standard output what is done as well. The two show the same.

- **`--stdoutmsglevel LEVEL`**, **`--stderrmsglevel LEVEL`**, **`--logmsglevel LEVEL`**\
  The least level of the messages that go to standard output, standard error, or the system log: trace, debug, info, warn, err, or fatal. See [adduser.conf(5)](adduser.conf.5.md).

- **`--group`**, **`--remove-home`**, **`--remove-all-files`**, **`--backup`**, **`--backup-to DIR`**, **`--backup-suffix SUFFIX`**\
  Accepted without effect.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`-v`**, **`--version`**\
  Show version information and exit.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so delgroup refuses there with status 82, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, a group also stays if it is the primary group of an account that another source of `/etc/nsswitch.conf` lists, such as a directory. If one cannot be asked, delgroup changes nothing and ends with status 82. [id(1)](id.md) says how each source is asked, and when one cannot be.

[Manual page](../../userland/man/pages/man8/delgroup.8) · [All commands](README.md)
