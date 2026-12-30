<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/faillock.8. Do not edit it by hand. -->

# faillock

Failed logins, and the locks that they lead to.

Compared with **Linux-PAM 1.7.0**, the version in Debian 13, in all of its [11 test cases](../../userland/faillock/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Rules](#rules) · [Settings](#settings) · [Exit status](#exit-status) · [Files](#files) · [Related](#related)

## Examples

See why somebody cannot log in, and end the lock.

```sh
faillock --user alice
faillock --user alice --reset
```

## Usage

```
faillock [--conf FILE] [--dir DIRECTORY] [--user USER] [--reset]
```

The module `pam_faillock` counts the failed logins of each user, and locks the account for a while when there are too many. faillock shows what it counted, and with `--reset` it ends a lock. Without `--user` it does so for every user with a file.

The attempts are in a folder with a file for each user, `/run/faillock` by default, in the format of Debian 13. The folder does not survive a restart unless the settings name another one. Only root can clear a file that is not their own, and a user can read their own.

Each line has the time, the kind of the source (TTY for a terminal, RHOST for another host, and SVC for a service), the source, and V if the attempt still counts, or I if it does not.

## Options

- **`--conf FILE`**\
  Read the settings from FILE.

- **`--dir DIRECTORY`**\
  Look in DIRECTORY, whatever the settings say.

- **`--user USER`**\
  Show or clear only the attempts of USER.

- **`--reset`**\
  Clear the attempts.

- **`--legacy-output`**\
  Show one line for each user: the name, how many attempts there are, and the last one.

- **`--help`**\
  Show the help.

- **`--version`**\
  Show the version.

## Limits

If the file of a user cannot be read or written, as on a full disk, a rule with the module refuses, because nobody knows then whether the account is locked.

A character of a source that could control a terminal is shown as a question mark.

The files that [faillog(8)](faillog.md) and tally programs use are others, and this program does not read them.

## Rules

The module stands in the rules of [pam.d(5)](pam.d.5.md) in three ways. preauth, in front of the password, refuses an account that is locked. authfail, behind it, counts a failure. authsucc, for a password that was right, forgets the failures, unless the account is locked. As a rule of the type account the module forgets them too.

```
auth     required                    pam_faillock.so preauth
auth     [success=1 default=ignore]  pam_unix.so
auth     [default=die]               pam_faillock.so authfail
auth     required                    pam_faillock.so authsucc
account  required                    pam_unix.so
```

## Settings

`/etc/security/faillock.conf` has a setting on each line, and the argument of a rule counts for more. A # starts a comment.

- **`deny = NUMBER`**\
  How many failures lock an account (3). 0 locks nobody.

- **`fail_interval = SECONDS`**\
  Only failures within this time count together (900).

- **`unlock_time = SECONDS`**\
  How long a lock lasts (600). With 0 or never, only faillock `--reset` ends it.

- **`even_deny_root`**\
  Lock root too.

- **`root_unlock_time = SECONDS`**\
  How long a lock of root lasts. The default is `unlock_time`.

- **`admin_group = GROUP`**\
  The members of GROUP count as root.

- **`dir = DIRECTORY`**\
  The folder with the files.

- **`silent`**\
  Do not tell the user about a lock.

- **`audit`**\
  Write the name of an unknown user to the log.

- **`no_log_info`**\
  Do not write to the log that an account is locked.

- **`local_users_only`**\
  Count only for the users in `/etc/passwd`.

- **`nodelay`**\
  Do not wait after a failure.

## Exit status

0, 1 for a wrong option or a user who does not exist, 2 if the folder cannot be read, or 3 for a file that cannot be read or written.

## Files

- **`/run/faillock`**\
  The failed attempts, in a file for each user.

- **`/etc/security/faillock.conf`**\
  The settings.

## Related

[pam.d(5)](pam.d.5.md), [pam\_modules(8)](pam_modules.md), [faillog(8)](faillog.md), [login(1)](login.md), [su(1)](su.md)

[Manual page](../../userland/man/pages/man8/faillock.8) · [All commands](README.md)
