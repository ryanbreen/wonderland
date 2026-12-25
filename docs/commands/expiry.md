<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/expiry.1. Do not edit it by hand. -->

# expiry

Check the caller’s password age.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [3 test cases](../../userland/expiry/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Usage

```
expiry [OPTIONS] -c | -f
```

The status of `-c` is 0 if nothing has to be done, 1 if the password has to be changed, 2 if it has been too old for longer than the grace period, and 3 if the account has expired. In the last two cases only the administrator can help, and `-f` says so and returns 1. If the password has to be changed, `-f` runs [passwd(1)](passwd.md).

To read `/etc/shadow` for somebody who is not root, expiry has to be set-group-ID shadow, as Debian's is, or set-user-ID root. It gives that up once it has read the files. A tree of `-R` has no caller, and the entry with the user ID 0 is taken.

## Options

- **`-c`**, **`--check`**\
  Return failure if the password needs renewal.

- **`-f`**, **`--force`**\
  Run passwd when a change is due.

- **`-R`**, **`--root DIR`**\
  Select an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so expiry refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

[Manual page](../../userland/man/pages/man1/expiry.1) · [All commands](README.md)
