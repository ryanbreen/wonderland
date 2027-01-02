<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/useradd.8. Do not edit it by hand. -->

# useradd

Create an account, or show or change the defaults for new ones.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [18 test cases](../../userland/useradd/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only other trees (`-R`) · FreeBSD: yes · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Files](#files) · [Environment](#environment) · [Limits](#limits) · [Where it works](#where-it-works)

## Examples

Make an account with a home directory, a shell, and a second group.

```sh
useradd -m -s /bin/bash -G audio alice
```

## Usage

```
useradd [OPTIONS] LOGIN
useradd -D [-b DIR] [-e DATE] [-f DAYS] [-g GROUP] [-s PATH]
```

The live database requires root. An update takes `.pwd.lock` and the files passwd.lock, shadow.lock, group.lock, and gshadow.lock beside the databases. While another program, such as [vipw(8)](vipw.md), has one of them, useradd changes nothing and its exit status is 1, or 10 for a group file.

A lock file that names a process that is gone is replaced. A change to `/etc/subuid` or `/etc/subgid` takes subuid.lock or subgid.lock too, and useradd changes nothing with status 16 or 18 while another program has it.

The next update puts back a set of files, those two among them, that a killed one left in part. The old contents of a file that changes stay beside it with `-` at the end of the name, as [passwd(5)](passwd.5.md) describes.

A DATE is a number of days since 1970, a date such as 2031-01-31, 31 Jan 2031, or 1/31/2031, or words such as tomorrow or 90 days, in all the forms of [date(1)](date.md). It is a day of UTC, and a time in it does not count. A number after the name of a month and a day is a year here, where the original program takes the 2031 of `Jan 1 2031` for the time 20:31 of this year. A day that no calendar has, such as 2031-02-30, is refused, and so is a single letter, which [date(1)](date.md) takes for a time zone. An empty DATE, and `-1`, clear the field. An interval of `-1` is none.

Next month, next year, next week, next day, and next Friday are one ahead, as [date(1)](date.md) and everybody else mean them. The original goes two ahead: on December 27, its next month is February 27. This difference is deliberate, because an account would otherwise stay open for longer than its administrator meant.

The files of a new home come from `/etc/skel`, and then from `/usr/etc/skel` those that `/etc/skel` does not have. They keep their times. A link is copied as a link, and one that leads into the skeleton leads to the same place in the home.

An ordinary account gets a range of subordinate user IDs and one of group IDs if `/etc/subuid` and `/etc/subgid` exist. It is the first free range of `SUB_UID_COUNT` or `SUB_GID_COUNT` IDs, 65536 unless login.defs(5) has another number, and a count of 0 gives none. Without a free range, or with a wrong number in login.defs(5), there is no account, and the exit status is 16 for user IDs and 18 for group IDs.

## Options

- **`-m`**, **`--create-home`**\
  Create the home, and fill it from the skeleton. Its mode is `HOME_MODE` of login.defs(5), or what UMASK there leaves, or 0700. Missing directories above it are created for root, with mode 0755. If something has the name of the home already, useradd says so and leaves it as it is, with its owner. A link that leads nowhere is an error with exit status 12.

- **`-s`**, **`--shell PATH`**\
  Set the login shell. With an empty PATH it is `/bin/sh`.

- **`-G`**, **`--groups LIST`**\
  Set comma-separated supplementary groups.

- **`-u`**, **`--uid ID`**\
  Select the user ID, which no other account may have without `-o`. An ID outside the range for its kind of account gives a warning.

- **`-d`**, **`--home-dir PATH`**\
  Set the home path.

- **`-r`**, **`--system`**\
  Allocate in the system ID range.

- **`-c`**, **`--comment TEXT`**\
  Set the account comment.

- **`-g`**, **`--gid GROUP`**\
  Select a primary group.

- **`-e`**, **`--expiredate DATE`**\
  Set the expiry day or clear with `-1`.

- **`-M`**, **`--no-create-home`**\
  Leave the filesystem unchanged.

- **`-P`**, **`--prefix DIR`**\
  Edit a caller-owned offline database.

- **`-U`**, **`--user-group`**\
  Create a same-named private group.

- **`-R`**, **`--root DIR`**\
  Resolve account paths under DIR.

- **`-N`**, **`--no-user-group`**\
  Create no group of the user's name. The primary group is that of `-g`, or GROUP of `/etc/default/useradd`, or 100.

- **`-o`**, **`--non-unique`**\
  Accept a user ID that another account has. This needs `-u`.

- **`-p`**, **`--password HASH`**\
  Set the password field to a hash, as crypt(3) makes one. Without this the account is locked. Other users can see the arguments of a command while it runs, so [chpasswd(8)](chpasswd.md) is the better way.

- **`-f`**, **`--inactive DAYS`**\
  Set the number of days from the expiry of the password until the account is locked. `-1` sets none.

- **`-b`**, **`--base-dir DIR`**\
  Name the home DIR/LOGIN, unless `-d` gives the home.

- **`-k`**, **`--skel DIR`**\
  Take the files of a new home from DIR. This needs `-m`.

- **`-K`**, **`--key KEY=VALUE`**\
  Use VALUE in place of the setting KEY of `/etc/login.defs`. The option may repeat. The settings are those for the ranges of user, group, and subordinate IDs, `CREATE_HOME`, `HOME_MODE`, UMASK, `USERGROUPS_ENAB`, `PASS_MAX_DAYS`, `PASS_MIN_DAYS`, and `PASS_WARN_AGE`. The last three are numbers of days, decimal, octal behind 0, or hexadecimal behind 0x. `-1` is no limit, and so is a value that is no number, which useradd reports. `MAIL_DIR`, `MAIL_FILE`, `MAX_MEMBERS_PER_GROUP`, `LASTLOG_UID_MAX`, and `FAILLOG_ENAB`, which this version does not use, are refused, as is a name that login.defs(5) does not have.

- **`-l`**, **`--no-log-init`**\
  Keep the entry that an earlier user of the ID has in `/var/log/faillog`. Without this it is cleared.

- **`-F`**, **`--add-subids-for-system`**\
  Give an account of `-r` subordinate IDs too.

- **`--badname`**\
  Accept any name that a record can hold. The option warns that it is deprecated, as the original does.

- **`-Z`**, **`--selinux-user USER`**\
  Refused, because there is no SELinux.

- **`-D`**, **`--defaults`**\
  Without other options, print the defaults for new accounts. With `-b`, `-e`, `-f`, `-g`, or `-s`, change those in `/etc/default/useradd`, whose comments and other lines stay. The file as it was before stays beside it as `/etc/default/useradd-`.

## Files

- **`/etc/default/useradd`**\
  The defaults: GROUP, GROUPS, HOME, INACTIVE, EXPIRE, SHELL, SKEL, USRSKEL, `CREATE_MAIL_SPOOL`, and `LOG_INIT`. GROUPS are the supplementary groups without `-G`. With `CREATE_MAIL_SPOOL=yes` an ordinary account gets an empty mailbox in `/var/mail`. `LOG_INIT=no` is `-l` for every account. INACTIVE and EXPIRE do not hold for the accounts of `-r`. Without SHELL the shell is `/bin/bsh` where that exists, and `/bin/bash` otherwise.

- **`/etc/subuid`**, **`/etc/subgid`**\
  The subordinate IDs.

- **`/var/log/auth.log`**\
  One record for each change of the live accounts, and for each that fails. A missing file is created with mode 0640. If the file cannot be written, as on a full disk, [syslogd(8)](syslogd.md) gets the record, and useradd warns. Its exit status is still that of the change.

## Environment

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**, **`LANGUAGE`**\
  The first of `LC_ALL`, `LC_MESSAGES`, and LANG that is not empty names the language of messages and of `--help`. LANGUAGE can then name several, as in de:fr, and they are tried in turn. Messages are in English in C, POSIX, C.UTF-8, and English, and where no translation is installed. `--version` and this page are always in English.

## Limits

Every value is checked, also one that a later option replaces. The first wrong one is named, and nothing changes. The groups of `-G` add up in no case: the last list counts.

Skeleton directories are limited to 64 levels, and special files in them are refused. Every directory above a home must belong to root, and only root may be able to write to it. A link there is followed if it belongs to root, and below the DIR of `-R` and `-P` it leads below DIR. A slash at the end of a home is dropped. An account cannot take the name of a group that exists unless `-g` or `-N` is given.

While a group still has LOGIN in its list, or gshadow has it as a member or an administrator, useradd refuses with status 9, because the account would get those rights. [groupmems(8)](groupmems.md) takes the name out, and so does [grpconv(8)](grpconv.md) if only gshadow has the group. The original makes the account.

`--btrfs-subvolume-home` and `--selinux-range` of the original are missing, and are refused as unknown options.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so useradd refuses there with status 1, unless `-R` or `-P` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, an ID or a name is taken too if another source of `/etc/nsswitch.conf` has it, such as a directory. If one cannot be asked, useradd says so in one warning and goes on, so the name or the ID can be another account's too. [id(1)](id.md) says how each source is asked, and when one cannot be. With `-R` or `-P` only the files of that tree count.

On FreeBSD useradd changes `/etc/master.passwd`, and pwd\_mkdb(8) makes the databases of it. [passwd(1)](passwd.md) says more under [Where it works](#where-it-works). The class of a new account is empty, which stands for default. `-f` is refused, because the file has no field for it.

[Manual page](../../userland/man/pages/man8/useradd.8) · [All commands](README.md)
