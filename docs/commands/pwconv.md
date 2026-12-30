<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/pwconv.8. Do not edit it by hand. -->

# pwconv

Move password fields into shadow.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [2 test cases](../../userland/pwconv/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Differences](#differences) for what is missing or different.

## Usage

```
pwconv [OPTIONS]
```

pwconv makes shadow agree with passwd, or makes a new shadow. A user or group of passwd without an entry in shadow gets one. A password in passwd moves to shadow, and x takes its place. An entry of shadow that passwd does not have is removed. A password that moves counts as changed on the current day, and a new entry has the aging of login.defs(5). Set `SOURCE_DATE_EPOCH`, in seconds, to give another day. Each file that changes is first copied to a file with `-` at the end of its name. If the old passwd has a password, only root can read its copy. The copy of shadow keeps its group, which can at most read it.

A line of passwd or shadow that is no entry stays in its place. When passwd has two lines of one name, pwconv changes nothing, and its exit status is 3. [pwck(8)](pwck.md) can repair that. If pwconv is stopped between the two files, or cannot write passwd, both are there. A login then takes the password of passwd where the field is neither x nor empty, and otherwise that of shadow, and pwconv can be run again. The locks of [vipw(8)](vipw.md) and the other account commands guard the change. While another program has one of them, pwconv changes nothing and its exit status is 5.

## Options

- **`-R`**, **`--root DIR`**\
  Work on the account tree in DIR, which the caller owns.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Differences

Without `/etc/passwd` at all, pwconv reports that, and its exit status is 1. The original says nothing.

When the field of a user in passwd is empty and shadow has a password, or a lock such as ! or \*, pwconv keeps that, puts x in passwd, and says so. The original puts the empty field in shadow: the account, which opens without a password while its field in passwd is empty, stays open.

A new shadow has the group and the mode of the other of shadow and gshadow. Without that one, it has mode 0640 and the group named shadow, or mode 0600 if group has no such name. That of the original has mode 0440.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so pwconv refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

FreeBSD keeps no hash in `/etc/passwd`, and has neither shadow(5) nor gshadow(5), so pwconv refuses there.

[Manual page](../../userland/man/pages/man8/pwconv.8) · [All commands](README.md)
