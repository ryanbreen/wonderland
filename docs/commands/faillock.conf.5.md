<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/faillock.conf.5. Do not edit it by hand. -->

# faillock.conf

How many failed logins lock an account, and for how long.

## Examples

The module stands in the rules of [pam.d(5)](pam.d.5.md) in three ways. preauth, in front of the password, refuses an account that is locked. authfail, behind it, counts a failure. authsucc, for a password that was right, forgets the failures, unless the account is locked. As a rule of the type account the module forgets them too.

Both forget them only if the whole authentication ended in success, and `pam_unix`, or a program that `pam_exec` gave the password with `expose_authtok`, found the password of this same user right in it. So authsucc takes nothing away before the last rule of auth has answered, and after a refusal all failures stay. A command of sudo that needs no password, a su by root, and a job of cron take no failures away, so they do not help somebody who guesses.

```
auth     required                    pam_faillock.so preauth
auth     [success=1 default=ignore]  pam_unix.so
auth     [default=die]               pam_faillock.so authfail
auth     required                    pam_faillock.so authsucc
account  required                    pam_unix.so
```

If the file with the failures of a user cannot be read or written, as on a full disk, these rules refuse, because nobody knows then whether the account is locked.

## Description

The module `pam_faillock` counts the failed logins of each user, and locks the account for a while when there are too many. `/etc/security/faillock.conf` has a setting on each line, and an argument of the same name in a rule counts for more. A # starts a comment. Without the file, the numbers in brackets below hold.

- **`deny = NUMBER`**\
  How many failures lock an account (3). 0 locks nobody.

- **`fail_interval = SECONDS`**\
  Only failures within this time count together (900).

- **`unlock_time = SECONDS`**\
  How long a lock lasts (600). With 0 or never, only faillock `--reset` ends it.

- **`even_deny_root`**\
  Lock root too.

- **`root_unlock_time = SECONDS`**\
  Lock root too, as with `even_deny_root`, and for this long. The default is `unlock_time`.

- **`admin_group = GROUP`**\
  The members of GROUP count as root. The primary group of a user counts too.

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

## Files

- **`/etc/security/faillock.conf`**\
  The settings.

- **`/run/faillock`**\
  The failed attempts, in a file for each user.

## Related

[faillock(8)](faillock.md), [pam.d(5)](pam.d.5.md), [pam\_modules(8)](pam_modules.md)

[Manual page](../../userland/man/pages/man5/faillock.conf.5) · [All commands](README.md)
