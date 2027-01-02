<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/usermod.8. Do not edit it by hand. -->

# usermod

Change an account.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [13 test cases](../../userland/usermod/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
usermod [OPTIONS] LOGIN
```

The live database requires root. An update takes `.pwd.lock` and the files passwd.lock, shadow.lock, group.lock, and gshadow.lock beside the databases. While another program, such as [vipw(8)](vipw.md), has one of them, usermod changes nothing and its exit status is 1, or 10 for a group file.

A lock file that names a process that is gone is replaced. A change to `/etc/subuid` or `/etc/subgid` takes subuid.lock or subgid.lock too, and usermod changes nothing while another program has it. The exit status is then 16 or 18.

The next update puts back a set of files, those two among them, that a killed one left in part. The old contents of a file that changes stay beside it with `-` at the end of the name, as [passwd(5)](passwd.5.md) describes.

A DATE is a number of days since 1970, a date such as 2031-01-31, 31 Jan 2031, or 1/31/2031, or words such as tomorrow or 90 days, in all the forms of [date(1)](date.md). It is a day of UTC, and a time in it does not count. A number after the name of a month and a day is a year here, where the original program takes the 2031 of `Jan 1 2031` for the time 20:31 of this year. A day that no calendar has, such as 2031-02-30, is refused, and so is a single letter, which [date(1)](date.md) takes for a time zone. An empty DATE, and `-1`, clear the field. An interval of `-1` is none.

Next month, next year, next week, next day, and next Friday are one ahead, as [date(1)](date.md) and everybody else mean them. The original goes two ahead: on December 27, its next month is February 27. This difference is deliberate, because an account would otherwise stay open for longer than its administrator meant.

The options `-v`, `-V`, `-w`, and `-W` may repeat. IDs are taken before others are given. Only one of `-L`, `-p`, and `-U` can be given.

## Options

- **`-a`**, **`--append`**\
  Add groups without removing existing memberships.

- **`-G`**, **`--groups LIST`**\
  Set comma-separated supplementary groups.

- **`-s`**, **`--shell PATH`**\
  Set the login shell. With an empty PATH it is `/bin/sh`.

- **`-l`**, **`--login NAME`**\
  Rename the login and update memberships.

- **`-L`**, **`--lock`**\
  Disable password authentication.

- **`-U`**, **`--unlock`**\
  Remove one password lock without creating an empty password.

- **`-d`**, **`--home PATH`**\
  Set the home path.

- **`-m`**, **`--move-home`**\
  Move the home of the user to the new path of `-d`, also to another file system. [Limits](#limits) says what that takes.

- **`-c`**, **`--comment TEXT`**\
  Set the account comment.

- **`-g`**, **`--gid GROUP`**\
  Select a primary group.

- **`-e`**, **`--expiredate DATE`**\
  Set the expiry day or clear with `-1`.

- **`-R`**, **`--root DIR`**\
  Resolve account paths under DIR.

- **`-P`**, **`--prefix DIR`**\
  Edit a caller-owned offline database.

- **`-r`**, **`--remove`**\
  Remove the user from the groups of `-G`, and from no other.

- **`-u`**, **`--uid ID`**\
  Change the user ID. The files in the home directory and the mailbox that belong to the old ID get the new one.

- **`-o`**, **`--non-unique`**\
  Accept a user ID that another account has. This needs `-u`.

- **`-p`**, **`--password HASH`**\
  Set the password field to a hash, as crypt(3) makes one. Other users can see the arguments of a command while it runs, so [chpasswd(8)](chpasswd.md) is the better way.

- **`-f`**, **`--inactive DAYS`**\
  Set the number of days from the expiry of the password until the account is locked. `-1` sets none.

- **`-v`**, **`--add-subuids FIRST-LAST`**\
  Give the user these subordinate user IDs, unless the user has them all.

- **`-V`**, **`--del-subuids FIRST-LAST`**\
  Take these subordinate user IDs from the user, who keeps the others of a range.

- **`-w`**, **`--add-subgids FIRST-LAST`**\
  The same as `-v`, for subordinate group IDs.

- **`-W`**, **`--del-subgids FIRST-LAST`**\
  The same as `-V`, for subordinate group IDs.

- **`-b`**, **`--badname`**\
  Accept any name that a record can hold. The option warns that it is deprecated, as the original does.

- **`-Z`**, **`--selinux-user USER`**\
  Refused, because there is no SELinux.

## Files

- **`/etc/subuid`**, **`/etc/subgid`**\
  The subordinate IDs. A new login name does not change them, as in the original.

- **`/var/mail`**\
  The mailbox follows a new login name and a new user ID.

- **`/var/log/auth.log`**\
  One record for each change of the live accounts, and for each that fails. A missing file is created with mode 0640. If the file cannot be written, as on a full disk, [syslogd(8)](syslogd.md) gets the record, and usermod warns. Its exit status is still that of the change.

## Exit status

- **`12`**\
  The account has its new IDs, but some of its files still have the old ones, for example because they are immutable, or because the home is a link itself. usermod names the first ten, and all others have changed. It is also the status of `-m` when the new home already exists, or when the home cannot be moved. Then nothing changes, where the original gives the account the new home and leaves the files in the old one.

## Limits

Every value is checked, also one that a later option replaces. The first wrong one is named, and nothing changes. The groups of `-G` add up in no case: the last list counts.

The user must have no running process while the name, the user ID, or the home really changes, or with `-V` or `-W`. usermod names one that it finds, after it has checked the rest of the request, and its exit status is 8.

The owner of files changes only in a home directory that belongs to the user. Links above it are followed, and those in it are not. If the home is a link itself, nothing in it changes, as in the original. Files elsewhere keep the old ID, and [find(1)](find.md) finds them with `-nouser`. For `-m`, every directory above the old home and the new one must belong to root, and only root may be able to write to it. A link there is followed if it belongs to root, and below the DIR of `-R` and `-P` it leads below DIR. The original also moves a home elsewhere, for example below `/dev/shm`.

To another file system, `-m` makes a copy, and removes the old home once the account has the new one. The copy has the owners, permissions, times, holes, hard links, and extended attributes of the files, ACLs included, and links, pipes, sockets, and devices as they are. An ACL that the new place gives to what is made there does not count. Links are not followed. Nobody but root can enter the new home until it is complete. If anything cannot be copied, or changes meanwhile, usermod names it, removes the copy, and changes nothing. That includes a file system that lacks the attributes of a file, or the room. The original refuses sockets and devices, and gives the account the new path although the files stay where they were.

A home with a mount point in it moves nowhere else, because what is mounted there would be copied and removed too, as the original does. On Linux and Breenix that takes the list `/proc/self/mountinfo`. Without it, for example in a [chroot(8)](chroot.md) that has no `/proc`, usermod refuses such a move. In a [chroot(8)](chroot.md) or a container whose `/proc` does not show the mounts of the whole system, it refuses to move a home that is a mount point. A file that changes after its copy, or that is new, stays in the old home, as does one that is immutable. usermod warns then and names the first ten, and its status is still 0. Flags of [chattr(1)](chattr.md) are not copied, nor the attributes of links, pipes, sockets, and devices, and on macOS no ACLs. A signal such as INT has its effect only after the change, copy included.

`-g` is allowed while the user has processes, as in the original. A file that such a process puts in the place of another one keeps its owner and group, unless they are the old ones of the account.

If usermod is killed while it gives the files of a home their new numbers, the account has its new ones and the home opens, but some files still have the old ones. chown `-R` `--from=OLD` NEW HOME gives them the new number. If it is killed during `-m`, before the account has its new home, the home is at its old place again. An unfinished copy on another file system stays then, for root alone, and can be removed. The next command that changes an account names both places when it finds that copy, or when it cannot give the home its old place again, for example because its file system is not mounted. The original leaves the home at the new place, and the account with the old path.

`--selinux-range` of the original is missing, and is refused as an unknown option.

## Where it works

On macOS the accounts are not in `/etc/passwd`, so usermod refuses there with status 1, unless `-R` or `-P` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

On Linux, an ID or a name is taken too if another source of `/etc/nsswitch.conf` has it, such as a directory. If one cannot be asked, usermod says so in one warning and goes on, so the name or the ID can be another account's too. [id(1)](id.md) says how each source is asked, and when one cannot be. With `-R` or `-P` only the files of that tree count.

On FreeBSD usermod changes `/etc/master.passwd`, and pwd\_mkdb(8) makes the databases of it. [passwd(1)](passwd.md) says more under [Where it works](#where-it-works). `-L` puts \*LOCKED\* before the hash, which stops a login with a key too. `-f` is refused, because the file has no field for it. With `-l` the account keeps its class and the times of the fields change and expire.

[Manual page](../../userland/man/pages/man8/usermod.8) · [All commands](README.md)
