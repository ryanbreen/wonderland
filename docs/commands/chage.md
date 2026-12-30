<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chage.1. Do not edit it by hand. -->

# chage

Display or set account aging dates.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [4 test cases](../../userland/chage/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Usage

```
chage [OPTIONS] LOGIN
```

The live database requires root. Another user can see the dates of the own account with `-l` where chage is set-group-ID shadow, as Debian's is, or set-user-ID root. It gives that up once it has read the files. An update takes `.pwd.lock` and the files passwd.lock, shadow.lock, group.lock, and gshadow.lock beside the databases. While another program, such as [vipw(8)](vipw.md), has one of them, chage changes nothing and its exit status is 1. A lock file that names a process that is gone is replaced. The next update puts back a set of files that a killed one left in part. The old contents of a file that changes stay beside it with `-` at the end of the name, as [passwd(5)](passwd.5.md) describes. A DATE is a number of days since 1970, a date such as 2031-01-31, 31 Jan 2031, or 1/31/2031, or words such as tomorrow or 90 days, in all the forms of [date(1)](date.md). It is a day of UTC, and a time in it does not count. A number after the name of a month and a day is a year here, where the original program takes the 2031 of `Jan 1 2031` for the time 20:31 of this year. A day that no calendar has, such as 2031-02-30, is refused, and so is a single letter, which [date(1)](date.md) takes for a time zone. An empty DATE, and `-1`, clear the field. An interval of `-1` is none.

Next month, next year, next week, next day, and next Friday are one ahead, as [date(1)](date.md) and everybody else mean them. The original goes two ahead: on December 27, its next month is February 27. This difference is deliberate, because an account would otherwise stay open for longer than its administrator meant.

Without an option that shows or sets something, chage asks for each field and shows its value, which an empty line keeps. An answer that is not valid ends the questions, and nothing changes.

## Options

- **`-l`**, **`--list`**\
  Show the current dates and intervals.

- **`-M`**, **`--maxdays N`**\
  Set the maximum password age.

- **`-E`**, **`--expiredate DATE`**\
  Set the expiry day or clear with `-1`.

- **`-d`**, **`--lastday DATE`**\
  Set the password change day or use 0 to require a change.

- **`-i`**, **`--iso8601`**\
  Display dates as YYYY-MM-DD.

- **`-m`**, **`--mindays N`**\
  Set the minimum password age.

- **`-I`**, **`--inactive N`**\
  Set the grace period after password expiry.

- **`-W`**, **`--warndays N`**\
  Set the expiration warning interval.

- **`-R`**, **`--root DIR`**\
  Resolve account paths under DIR.

- **`-P`**, **`--prefix DIR`**\
  Edit a caller-owned offline database.

## Environment

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names of months that `-l` writes. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so chage refuses there with status 1, unless `-R` or `-P` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD chage changes `/etc/master.passwd`, and pwd\_mkdb(8) makes the databases of it. [passwd(1)](passwd.md) says more under [Where it works](#where-it-works). It has the end of an account (`-E`) and the time when the password has to be changed, which `-d` 0 sets to now. Nobody knows there when the password was set, and `-l` says so. There is no field for another `-d` and for `-m`, `-M`, `-W`, and `-I`, which are refused.

[Manual page](../../userland/man/pages/man1/chage.1) · [All commands](README.md)
