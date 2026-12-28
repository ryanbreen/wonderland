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

On Linux, accounts can also have the other sources that the lines passwd and group of `/etc/nsswitch.conf` name, such as ldap or sss. A program that is linked with the system's C library asks them through it. A static one, as for the musl targets, cannot load the modules of that library. It reads the files of extrausers and those of nss-systemd(8), and asks the services in `/run/systemd/userdb`. It finds the accounts of every other source, such as ldap, sss, or nis, through nscd(8) or systemd-userdbd.service(8), so one of the two must run.

Those two say the same of an account that is not there and of a directory that is down. So a static program takes nobody's word that an account is missing: where `/etc/nsswitch.conf` names such a source, and no source has the account, it says that nobody can tell, and that is an error. The manual pages of other commands call this a source that cannot be asked. A record of nss-systemd(8) that cannot be read is an error too.

A source that was never set up on this system counts as empty, because stock systems name some that nothing there starts. That is sss without `/etc/sssd/sssd.conf`, without a file in `/etc/sssd/conf.d` whose name ends with `.conf`, and without the socket `/var/lib/sss/pipes/nss`, which sssd(8) makes when it first runs, also with a configuration in another place. It is ldap without `/etc/nslcd.conf`, `/etc/libnss-ldap.conf`, `/etc/ldap.conf`, and the socket `/var/run/nslcd/socket`, and nis without a domain name. If the user may not look there, the source counts as set up.

Where the source is compat, `passwd_compat` and `group_compat` say what the line + in `/etc/passwd` and `/etc/group` stands for, and it is nis without them. Such a program does not take the accounts of lines that name a user, a group, or a netgroup, or that change a field. What stands in brackets has no effect.

Such a program finds the further groups that a source gives an account only in extrausers and through systemd-userdbd.service(8), or through nscd(8).

## Related

[groups(1)](groups.md), [whoami(1)](whoami.md), [logname(1)](logname.md)

[Manual page](../../userland/man/pages/man1/id.1) · [All commands](README.md)
