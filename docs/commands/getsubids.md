<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/getsubids.1. Do not edit it by hand. -->

# getsubids

List a user's subordinate ID ranges.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [15 test cases](../../userland/getsubids/suite).

## Examples

Show the group numbers that alice may use in a namespace.

```sh
getsubids -g alice
```

## Usage

```
getsubids [-g] user
```

Print the subordinate user ID ranges that `/etc/subuid` gives *user*, or with `-g` the subordinate group ID ranges in `/etc/subgid`, one a line: its number from 0, the user, its first ID, and its count.

Each line of those files is *owner*:*start*:*count*, where the owner is a login name or a numeric user ID. A line belongs to *user* when its owner is *user* itself, or the user ID of the account *user* names. The numbers may be decimal, octal with a leading 0, or hexadecimal with a leading 0x. Lines that do not parse are skipped.

Only a first argument of `-g` or `-h` is an option.

## Options

- **`-g`**\
  List subordinate group ID ranges.

- **`-h`**\
  Print the usage on standard error, and fail.

- **`--help`**\
  Show the help and exit.

- **`--version`**\
  Show the version and exit.

## Exit status

0 when the user has a range, and 1 otherwise, with the message "Error fetching ranges".

## Files

`/etc/subuid`, `/etc/subgid`

## Related

subuid(5), subgid(5)

[Manual page](../../userland/man/pages/man1/getsubids.1) · [All commands](README.md)
