<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/pwunconv.8. Do not edit it by hand. -->

# pwunconv

Restore password fields to passwd.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [2 test cases](../../userland/pwunconv/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Differences:** Without `/etc/passwd` at all, pwunconv reports that, and its exit status is 1. The original says nothing.
>
> The original removes shadow with a damaged line in it, and the password is lost. Of two lines of one name it takes the first. It leaves an empty field of passwd empty, and loses the password.

## Usage

```
pwunconv [OPTIONS]
```

pwunconv copies each password of shadow to passwd, and removes shadow. Everyone can read passwd, and so the hashes in it. The aging of the passwords is lost. The old passwd is kept as passwd-, which only root can read. No copy of shadow is made. Without shadow, pwunconv does nothing.

[su(1)](su.md), [login(1)](login.md), [sudo(8)](sudo.md), [sshd(8)](sshd.md), [sulogin(8)](sulogin.md), [vlock(1)](vlock.md), and the other commands that ask for a password then find it in passwd. The commands that change an account then keep its password in passwd. What has no place there is refused until [pwconv(8)](pwconv.md) makes shadow again: [chage(1)](chage.md), the options of [passwd(1)](passwd.md) for days, and `-e` and `-f` of [useradd(8)](useradd.md) and [usermod(8)](usermod.md).

A line of passwd that is no entry stays in its place. Lines of shadow for a name that passwd does not have go with the file. When passwd has two lines of one name, pwunconv changes nothing, and its exit status is 3. The same happens when passwd has x for a name, and the line of that name is damaged in either file, or shadow has two of them, because a password would be lost. [pwck(8)](pwck.md) can delete such a line, and [vipw(8)](vipw.md) can correct it. pwunconv also refuses with status 3 when passwd has an empty field for a name with a password in shadow. The password would be lost. A login of the original takes an empty field there for no password, whatever shadow has. Put an x in the field with [vipw(8)](vipw.md). If pwunconv is stopped between the two files, both are there. A login then takes the password of passwd where the field is neither x nor empty, and otherwise that of shadow, and pwunconv can be run again. The locks of [vipw(8)](vipw.md) and the other account commands guard the change. While another program has one of them, pwunconv changes nothing and its exit status is 5.

## Options

- **`-R`**, **`--root DIR`**\
  Work on the account tree in DIR, which the caller owns.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Where it works

On Breenix, pwunconv refuses the running system with status 1, because other programs of Breenix read only shadowed files. `-R` names another tree.

On macOS the accounts are not in `/etc/passwd`, so pwunconv refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

FreeBSD keeps no hash in `/etc/passwd`, and has neither shadow(5) nor gshadow(5), so pwunconv refuses there.

[Manual page](../../userland/man/pages/man8/pwunconv.8) · [All commands](README.md)
