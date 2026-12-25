<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/id.1. Do not edit it by hand. -->

# id

Display user and group credentials.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 10 of its [12 test cases](../../userland/id/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** Wonderland refuses `-Z` and `--context` because it has no SELinux label to print.

## Examples

Print the names of all of your groups.

```sh
id -Gn
```

## Usage

```
id [OPTION]... [USER]...
```

With no account, report the process credentials. Give names or numeric IDs to look up accounts instead.

## Options

- **`-u`**, **`-g`**, **`-G`**\
  Select the user ID, primary group ID or group list. Choose just one of these output modes.

- **`-n`**, **`-r`**, **`-z`**\
  In a selected mode print names, choose real IDs over effective IDs or separate values with NUL. The compatibility flag `-a` changes nothing.

## Where it works

The groups of an account are those that the C library of the system gives, as at a login. On Linux it can count a group whose line in `/etc/group` is commented out, as with the original on Debian 13. Breenix does not. Remove the line to end a membership.

## Related

[groups(1)](groups.md), [whoami(1)](whoami.md), [logname(1)](logname.md)

[Manual page](../../userland/man/pages/man1/id.1) · [All commands](README.md)
