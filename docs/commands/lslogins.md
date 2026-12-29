<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lslogins.1. Do not edit it by hand. -->

# lslogins

List accounts and login activity.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [39 test cases](../../userland/lslogins/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
lslogins [OPTIONS] [LOGIN]
```

List the accounts, one on a line, or report on the account that the operand names. Lists of accounts and groups use commas. Data that is missing, or that the caller may not read, leaves empty cells. That goes for a file that an option names too.

A number is an ID, and never a name of digits. It can have a sign, start with 0 for octal, or start with 0x for hexadecimal. Where accounts share the ID, the first in the file is the one that is meant. An ID that no account has gives an empty report and status 0, as from the original, and a name that no account has gives an error and status 1.

### Passwords

PWD-EMPTY is 1 for an account whose password field is empty, or has only marks. PWD-LOCK is 1 for a lock mark in front of a whole password, or one without a password. PWD-DENY is 1 where the field holds something that no password can match. PWD-METHOD names the method of the password: MD5, Blowfish, bcrypt, NT, SHA-256, SHA-512, scrypt, bsdicrypt, yescrypt, or gost-yescrypt. The name says what the field starts with, and not that crypt(3) of this system can check it.

### Dates

A short date is the time for today, the day and the time for this year, and the day alone for other years. The days of passwords are days of UTC in every time zone.

### Differences

The original leaves out an account whose primary group does not exist, leaves GROUP empty, and lists one account for each ID. This lslogins lists every account, and fills GROUP. The report on one account has no line for the primary group unless `-o` asks for it.

## Options

- **`-a`**, **`--acc-expiration`**\
  Show password ages and account expiration.

- **`--btmp-file FILE`**\
  Read failed logins here.

- **`-c`**, **`--colon-separate`**\
  Use colons between fields.

- **`-e`**, **`--export`**\
  Print quoted assignments.

- **`-f`**, **`--failed`**\
  Include the last failed login.

- **`-G`**, **`--supp-groups`**\
  Include supplementary groups.

- **`-g`**, **`--groups LIST`**\
  Select the members that these groups list, by name or ID. With `-l`, the accounts of both lists are shown. A LOGIN beside the options is reported alone, whatever `-l` and `-g` list.

- **`-L`**, **`--last`**\
  Include the last login.

- **`-l`**, **`--logins LIST`**\
  Select logins, by name or ID.

- **`-n`**, **`--newline`**\
  Print fields on separate lines.

- **`--noheadings`**\
  Omit the heading.

- **`--notruncate`**\
  Preserve full values.

- **`-o`**, **`--output LIST`**\
  Select columns, or use + to append. It does not go with `-a`, `-G`, `-L`, `-p`, or `-Z`.

- **`--output-all`**\
  Show every column.

- **`-p`**, **`--pwd`**\
  Include password status.

- **`-r`**, **`--raw`**\
  Skip column padding.

- **`-s`**, **`--system-accs`**\
  Select system accounts.

- **`--time-format FORMAT`**\
  Choose short, full, or iso dates.

- **`-u`**, **`--user-accs`**\
  Select regular accounts.

- **`--wtmp-file FILE`**\
  Read successful logins here.

- **`--lastlog-file FILE`**\
  Read indexed login times here.

- **`--lastlog2-file FILE`**\
  Read the database of lastlog2 here, in place of `/var/lib/lastlog/lastlog2.db`. Debian 13 keeps last logins there. An account's login in the wtmp file counts first, then the one in this database, and then the one in the lastlog file.

- **`-y`**, **`--shell`**\
  Use shell identifiers for headings.

- **`-Z`**, **`--context`**\
  Include the security context when available.

- **`-z`**, **`--print0`**\
  End records with a zero byte, and write them as `-r` does. The original leaves out the zero byte, so that its records run together.

- **`-R`**, **`--root DIR`**\
  Select an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Display this summary.

- **`-V`**, **`--version`**\
  Print the program version.

## Limits

The original passes over a lastlog2 database that is damaged. lslogins says so, and stops.

With `-g` and a LOGIN, the original can report a member of the group in place of LOGIN.

An account whose primary group has no line in group(5) is listed. The original leaves it out, or says that it cannot find it.

`-R` (`--root`) is an addition.

## Environment

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names of days and months in a date. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so lslogins refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On FreeBSD the last logins come from `/var/log/utx.log`, and those of a tree without that file from its `/var/log/wtmp`. FreeBSD has no log of failed ones.

[Manual page](../../userland/man/pages/man1/lslogins.1) · [All commands](README.md)
