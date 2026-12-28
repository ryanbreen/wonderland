<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/id.1. Do not edit it by hand. -->

# id

Display user and group credentials.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 10 of its [12 test cases](../../userland/id/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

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

## Limits

Wonderland refuses `-Z` and `--context` because it has no SELinux label to print.

A directory that does not list its accounts and groups can have one with a name of digits that nothing here shows: an account in no group but its own, or any group, if sssd has its configuration in another place or the user may not read it. It counts as missing, and then [chown(1)](chown.md), [chgrp(1)](chgrp.md), and the others take the name for an ID, because a number has to go on working where there is a directory. A plus sign before a number always means the ID.

A source in `/etc/nsswitch.conf` whose library is not installed counts as one that does not have the account, so `[UNAVAIL=return]` after it does not end the search.

## Where it works

The groups of an account are those that the C library of the system gives, as at a login. On Linux it can count a group whose line in `/etc/group` is commented out, as with the original on Debian 13. Breenix does not. Remove the line to end a membership.

On Linux, accounts can also have the other sources that the lines passwd and group of `/etc/nsswitch.conf` name. id reads the files of extrausers and those of nss-systemd(8), and asks the services in `/run/systemd/userdb`. For every other source, such as ldap, sss, or nis, it runs the [getent(1)](getent.md) of the system, `/usr/bin/getent`, if that is not one of these programs and only root can change it. Without such a one, it asks systemd-userdbd.service(8), so that has to run then.

The system says the same of an account that is not there and of a directory that is down. So an account that no source has counts as missing, as with the original, unless nothing listens at the socket of sssd(8) or of nslcd(8). Then id says that nothing answers for the source, and that is an error. The manual pages of other commands call this a source that cannot be asked. A record of nss-systemd(8) that cannot be read is an error too.

A source that was never set up on this system counts as empty, because stock systems name some that nothing there starts. That is sss without `/etc/sssd/sssd.conf`, without a file in `/etc/sssd/conf.d` whose name ends with `.conf`, and without the socket `/var/lib/sss/pipes/nss`, which sssd(8) makes when it first runs, also with a configuration in another place. It is ldap without `/etc/nslcd.conf`, `/etc/libnss-ldap.conf`, `/etc/ldap.conf`, and the socket `/var/run/nslcd/socket`, and nis without a domain name. If the user may not look there, the source counts as set up.

The words in brackets in those lines count, as [getent(1)](getent.md) explains them: after files `[NOTFOUND=return]` no other source is asked. The files themselves are always asked first. The groups of an account come from all sources of the line group, or from the line initgroups if there is one. Then the first source that has groups for the account is the last one, and `/etc/group` does not count unless that line names files.

A directory can take a name with other capitals, as sssd does with `case_sensitive` = false. The account then has the name that the directory gives.

The getent of the system takes a name of digits for an ID. So for such a name, sss is asked for it in every domain of `/etc/sssd/sssd.conf` and `/etc/sssd/conf.d`, which only root can read, and any other source for its whole list. If several domains have the name, the first one of `domain_resolution_order` counts, and then of domains in the part \[sssd].

It is an error if a source has the name and its ID is not known: the source still knows groups of that name's account, or several domains have the name, with different IDs, and those files do not give their order. That counts for more than a source that cannot be asked, whichever comes first. [chown(1)](chown.md) and the others that would take the name for an ID refuse it too, and say that a plus sign before it means the number.

If the getent of the system or a service says nothing for 20 seconds after a question, the source counts as one that cannot be asked, and id ends that getent. A name of digits can take several questions.

Where the source is compat and `/etc/passwd` or `/etc/group` has a line that starts with +, getent is asked about the names that the file lacks. `passwd_compat` and `group_compat` say what the line stands for, and it is nis without them.

## Related

[groups(1)](groups.md), [whoami(1)](whoami.md), [logname(1)](logname.md)

[Manual page](../../userland/man/pages/man1/id.1) · [All commands](README.md)
