<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/lastlog.8. Do not edit it by hand. -->

# lastlog

Report the most recent login per account.

Compared with **shadow-utils 4.13.1** in all of its [6 test cases](../../userland/lastlog/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Show the accounts that logged in during the last week.

```sh
lastlog -t 7
```

## Usage

```
lastlog [-R DIR] [-u LOGIN|RANGE] [-b DAYS] [-t DAYS]
```

Read `/etc/passwd` and look up each numeric ID in `/var/log/lastlog`. Mark accounts with no recorded login.

On macOS the accounts come from the directory service, and the logins from the system's own records of them. With `-R`, both files under DIR are read.

## Options

- **`-u`**, **`--user`**\
  Select a login name, numeric ID, or inclusive range such as 10-20. Either end of a range can be left open.

- **`-b`**, **`--before`**\
  Select logins at least DAYS old.

- **`-t`**, **`--time`**\
  Select logins in the past DAYS.

- **`-R`**, **`--root`**\
  Read the two files relative to DIR.

## Where it works

Where there is no lastlog file, the logins come from `/var/log/utx.lastlogin` on FreeBSD, also below the DIR of `-R`, and on macOS from getlastlogx(3), unless `-R` names another tree.

## Related

[last(1)](last.md)

[Manual page](../../userland/man/pages/man8/lastlog.8) · [All commands](README.md)
