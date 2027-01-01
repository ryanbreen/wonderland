<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/passwd.1. Do not edit it by hand. -->

# passwd

Change a password or inspect its status.

Compared with **shadow-utils 4.17.5**, the version in Debian 13, in all of its [12 test cases](../../userland/passwd/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only other trees (`-R`) · FreeBSD: yes · Breenix: yes

> [!NOTE]
> **Limits:** The options `-l`, `-u`, and `-d` of one run exclude each other here.
>
> While one program writes a change of the accounts, the others that change them wait.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

## Examples

Change your password.

```sh
passwd
```

As root, lock an account's password.

```sh
passwd -l alice
```

## Usage

```
passwd [OPTIONS] [LOGIN]
```

Ordinary callers must verify their existing password, if they have one. Administrative updates require root. An ordinary user's new password has 6 to 1024 bytes, or 511 with yescrypt, and it cannot be the present one. Root may set any password from 1 byte up to the same limit.

The passwords are read from the terminal without echo. When standard input is no terminal, they are read from there, one line each, in the order of the questions: the current password, unless root calls, the new one, and the new one again. After an empty or a short password, or the present one, passwd asks up to two more times.

On a Linux or Breenix system with rules in [pam.d(5)](pam.d.5.md), those of the service passwd choose the new password, in place of what is said above: which questions there are, how often they come, how long the password must be, whether it may be an old one, and the method of its hash. [pwquality.conf(5)](pwquality.conf.5.md) holds it against a dictionary, if a rule has `pam_pwquality`. If the rules refuse, the password stays, and passwd ends with status 10. That goes for a new password for this system. The other options, `-R`, and `-P` ask no rules, and neither do [chpasswd(8)](chpasswd.md) and [newusers(8)](newusers.md).

On Linux and Breenix, the new password is stored with the method yescrypt (`$y$`), as Debian's passwd does it. That needs another program, `/usr/libexec/yescrypt-hash`. Without it, passwd says so and uses SHA512 (`$6$`), as it always does on other systems. An installation of Breenix in the DIR of `-R` or `-P` needs that program too, or its passwords get SHA512. `YESCRYPT_COST_FACTOR` in `/etc/login.defs` is the cost of yescrypt, 1 to 11, and 5 without it. `SHA_CRYPT_MIN_ROUNDS` and `SHA_CRYPT_MAX_ROUNDS` there are the iterations of SHA512, as [chpasswd(8)](chpasswd.md) says. The current password can have a hash of another method. [passwd(5)](passwd.5.md) says which hashes can be checked, and which program a yescrypt one needs.

Only a process without elevated IDs may select an offline tree.

The day of the last change becomes today with a new password, and 0 with `-e`. The other options leave it as it is, but below the DIR of `-P` each of them sets it to today, as with the original.

Without LOGIN, passwd sets the password of the caller, or shows the caller's entry with `-S`. The options that change another field need LOGIN, and passwd ends with status 2 without it.

## Options

- **`-l`**, **`--lock`**\
  Disable password authentication.

- **`-u`**, **`--unlock`**\
  Remove one password lock. A lock without a password behind it stays, and the exit status is 3.

- **`-d`**, **`--delete`**\
  Clear the stored password.

- **`-e`**, **`--expire`**\
  Require a change at the next login.

- **`-S`**, **`--status`**\
  Show the state and aging fields.

- **`-a`**, **`--all`**\
  With `-S`, report every account.

- **`-n`**, **`--mindays DAYS`**\
  Set the minimum age. Until then only root can change the password again, unless it has to be changed.

- **`-x`**, **`--maxdays DAYS`**\
  Set the maximum age.

- **`-i`**, **`--inactive DAYS`**\
  Set the grace period.

- **`-w`**, **`--warndays DAYS`**\
  Set the warning interval.

- **`-q`**, **`--quiet`**\
  Omit the message after a change of the other fields, and with `-k` the name of the account.

- **`-k`**, **`--keep-tokens`**\
  Hold root to what an ordinary user is held to when the account has a password: root is asked for the current one, and passwd changes nothing before the minimum age, or when the account or its password has expired for good. A password that has not expired is changed too, as with Debian's passwd, whose manual page says otherwise. It goes with no option that changes another field, and not with `-S`.

- **`-r`**, **`--repository NAME`**\
  Change the password in this place. NAME can only be files, which is the default. Any other one, such as nis or ldap, is an error with status 6.

- **`-s`**, **`--stdin`**\
  Take the new password from standard input, without a question: the first line there, or all of it where there is no end of a line. A terminal is read like a file, and shows what is typed. Only root can use this, and the exit status is otherwise 6. Without a password there, nothing changes, and the exit status is 10, where that of the original is 0. With an option that changes another field, or with `-S`, nothing is read.

- **`-P`**, **`--prefix DIR`**\
  Read and update account files below DIR.

- **`-h`**, **`--help`**\
  Show usage.

- **`-R`**, **`--root DIR`**\
  Use an offline account tree owned by the caller.

## Exit status

- **`2`**\
  The options or operands do not go together.

- **`3`**\
  The lock has no password behind it.

- **`5`**\
  The account files are in use.

- **`6`**\
  An option is not known, or its value is wrong.

- **`10`**\
  The password was not changed.

## Files

- **`/var/log/auth.log`**\
  One record for each change of the live accounts, and for each that fails. A missing file is created with mode 0640. If the file cannot be written, as on a full disk, [syslogd(8)](syslogd.md) gets the record, and passwd warns. Its exit status is still that of the change.

- **`/etc/pam.d/passwd`**\
  The rules, if this system has any. See [pam.d(5)](pam.d.5.md).

## Where it works

On macOS the accounts are not in `/etc/passwd`, so passwd refuses there with status 1, unless `-R` or `-P` names another tree. Apple's tools for accounts are dscl(1) and sysadminctl(8).

FreeBSD has its accounts in `/etc/master.passwd`, which has the hash too, and no `/etc/shadow`. passwd and the other commands for accounts here write that file: a new one beside it, under the lock that pw(8) and [vipw(8)](vipw.md) take, and pwd\_mkdb(8) makes the databases and `/etc/passwd` of it. The old file stays until the new one is whole. If `pwd_mkdb` does not take the new one, nothing changes.

The lock is on master.passwd and on group at once, and it stays until a change is complete in both. So pw waits, and the system's vipw and chsh say that the file is busy. When a command here is killed halfway, its lock is gone, and the system's programs can go on at once. The next command here puts the rest in order: it takes the lost change back, or completes it if another program has already changed what it wrote. It never takes back what the other program changed. After a crash of the machine between the renames of the files, the databases can disagree, so that a new account cannot log in, until that next command. When one of the system's programs edits an account in the moment between such a crash and that command, the account can miss a further group that it was to get.

A new password is hashed as `passwd_format` of the class default in login.conf(5) says. For md5 and des, which are too weak, and for yescrypt, which crypt(3) there does not know, it is SHA512. A password of more than 127 bytes is refused. passwordtime of the class says when a new password has to be changed.

passwd `-l` puts \*LOCKED\* before the hash, as pw(8) does. That stops every kind of login there, also one with a key, where the lock of shadow(5) stops only the password. master.passwd(5) has no field for the least and the greatest age of a password, the days of a warning, and the days until an account is inactive, so options that set these are refused.

[Manual page](../../userland/man/pages/man1/passwd.1) · [All commands](README.md)
