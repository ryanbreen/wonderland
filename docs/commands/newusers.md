<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/newusers.8. Do not edit it by hand. -->

# newusers

Create or update accounts in a batch.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [8 test cases](../../userland/newusers/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** New accounts and groups on Linux where `/etc/nsswitch.conf` names a directory, such as `ldap` or `sss`, and the directory is set up. A static build cannot tell for sure that the directory lacks a name or an ID, so it warns and can take one that is used there. [Limits](#limits) has more.

## Usage

```
newusers [OPTIONS] [FILE]
```

Supply seven colon-separated fields per row for login, password, user ID, group, comment, home, and shell. An empty password preserves an existing value or locks a new account. Empty IDs request allocation. A group that does not exist is made, with the number of the user ID if that is free and in the range of login.defs. New homes require an existing parent. Login names and IDs must remain valid and unique in the account database.

A login that exists keeps its user ID and its group, whatever the row says, and its comment, home, and shell where the row leaves them empty.

A login that has no subordinate user and group IDs gets a range of each, as [useradd(8)](useradd.md) describes, if `/etc/subuid` and `/etc/subgid` exist. If there is no free range, no row is applied.

## Options

- **`-r`**, **`--system`**\
  Allocate system IDs, and omit subordinate IDs. The aging limits are those of login.defs(5), as for the other accounts.

- **`-b`**, **`--badname`**\
  Accept user and group names that new accounts do not get otherwise, and say that the option is deprecated. A name still cannot be empty, longer than 255 bytes, . or .., start with `-` or +, or hold a comma, a slash, or a control character, all of which the original takes.

- **`-R`**, **`--root DIR`**\
  Select an offline account tree owned by the caller.

- **`-h`**, **`--help`**\
  Display this summary.

- **`--version`**\
  Print the program version.

## Limits

The original gives the user ID of a row to a new account even when another account has it, or when it is 0. This one refuses the row, unless it has the name of that account in the place of the number.

The original takes a file, or anything else that is not a directory, for the home of a new account when it is there already.

## Exit status

0 when every row was applied, and 1 for any failure, when no row was. A home that cannot be made is such a failure, also because something other than a directory has its name.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so newusers refuses there with status 1, unless `-R` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, an ID or a name is taken too if another source of `/etc/nsswitch.conf` has it, such as a directory. If one cannot be asked, newusers says so in one warning and goes on, so the name or the ID can be another account's too. [id(1)](id.md) says which sources a static program can ask. Where ldap, sss, or nis is set up, it warns about every new name or ID, because nothing tells it for sure that the directory lacks the account. With `-R` only the files of that tree count.

[Manual page](../../userland/man/pages/man8/newusers.8) · [All commands](README.md)
