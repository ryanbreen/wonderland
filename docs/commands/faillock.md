<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/faillock.8. Do not edit it by hand. -->

# faillock

Show failed logins, and end the locks that they lead to.

Compared with **Linux-PAM 1.7.0**, the version in Debian 13, in all of its [11 test cases](../../userland/faillock/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Exit status](#exit-status) · [Files](#files) · [Where it works](#where-it-works) · [Related](#related)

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

The module `pam_faillock` counts the failed logins of each user, and locks the account for a while when there are too many. faillock shows what it counted, and with `--reset` it ends a lock. Without `--user` it does so for every user with a file. [faillock.conf(5)](faillock.conf.5.md) says how many failures lock an account, and for how long, and has rules to copy.

The attempts are in a folder with a file for each user, `/run/faillock` by default, in the format of Debian 13. The folder does not survive a restart unless the settings name another one. A user can read and clear their own file, and root can do so for everybody.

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

## Exit status

0, 1 for a wrong option or a user who does not exist, 2 if the folder cannot be read, or 3 for a file that cannot be read or written.

## Files

- **`/run/faillock`**\
  The failed attempts, in a file for each user.

- **`/etc/security/faillock.conf`**\
  The settings.

## Where it works

On macOS and FreeBSD no program counts attempts in this way, so there is something to show only for a folder from another system, with `--dir`.

## Related

[faillock.conf(5)](faillock.conf.5.md), [pam.d(5)](pam.d.5.md), [pam\_modules(8)](pam_modules.md), [faillog(8)](faillog.md), [login(1)](login.md), [su(1)](su.md)

[Manual page](../../userland/man/pages/man8/faillock.8) · [All commands](README.md)
