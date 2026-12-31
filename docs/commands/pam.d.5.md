<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/pam.d.5. Do not edit it by hand. -->

# pam.d

The rules for who gets in, and for what a session gets.

> [!NOTE]
> **Limits:** [sulogin(8)](sulogin.md), [vlock(1)](vlock.md), [ftpd(8)](ftpd.md), [chpasswd(8)](chpasswd.md), [newusers(8)](newusers.md), and [gpasswd(1)](gpasswd.md) do not read these files. They check passwords and accounts themselves, as their pages say.

**On this page:** [Examples](#examples) · [Description](#description) · [Files of rules](#files-of-rules) · [Rules](#rules) · [When rules are damaged](#when-rules-are-damaged) · [Programs in a session](#programs-in-a-session) · [Files](#files) · [Related](#related)

## Examples

Let the members of the group wheel become root with their password, and nobody else. This is a file `/etc/pam.d/su`:

```
auth       sufficient  pam_rootok.so
auth       required    pam_wheel.so
auth       required    pam_unix.so
account    required    pam_unix.so
session    required    pam_env.so
session    required    pam_limits.so
session    required    pam_unix.so
password   required    pam_unix.so
```

Refuse each service that has no file. This is `/etc/pam.d/other`:

```
auth       required    pam_warn.so
auth       required    pam_deny.so
account    required    pam_deny.so
session    required    pam_deny.so
password   required    pam_deny.so
```

Lock an account for ten minutes after three wrong passwords:

```
auth  required  pam_faillock.so preauth
auth  [success=1 default=ignore]  pam_unix.so
auth  [default=die]  pam_faillock.so authfail
auth  required  pam_faillock.so authsucc
```

Let [sshd(8)](sshd.md) ask for a password and then for a code of the user's phone:

```
auth  required  pam_unix.so
auth  required  pam_google_authenticator.so
```

## Description

On Linux and Breenix, [su(1)](su.md), [runuser(1)](runuser.md), [login(1)](login.md), [sudo(8)](sudo.md), [sudoedit(8)](sudoedit.md), [passwd(1)](passwd.md), [chsh(1)](chsh.md), [chfn(1)](chfn.md), [cron(8)](cron.md), [crond(8)](crond.md), [atd(8)](atd.md), and [sshd(8)](sshd.md) with UsePAM yes ask the rules of the system, mostly those in `/etc/pam.d`, who gets in, whether an account may be used now, and what happens when a session starts and ends. They have the form of the files of PAM on other systems, so the files that a Debian system has work as they are.

The names of the modules in a rule stand for modules of Wonderland, which are a part of each of these programs. [pam\_modules(8)](pam_modules.md) lists them. That is a choice: these programs have the rights of root, and load no code of others. No file of a module is ever loaded. For something that is not in the list, such as a directory server, `pam_exec` runs a program of your own. A rule with a module that is not in that list is not left out: it answers with the error `module_unknown`, and its control says what comes of that. With required, for example, nobody gets in. The log says which module it was.

A system without the folders `/etc/pam.d` and `/usr/lib/pam.d` and without the file `/etc/pam.conf` has no such rules. One of the three is enough, even an empty folder. There each program checks the password and the account itself, as its page says. That is so on FreeBSD and macOS too, where those files belong to the system's own library. Only sshd reads them on FreeBSD too, in the form that they have there, as [sshd(8)](sshd.md) says under HOSTS.

## Files of rules

A program asks for the rules of a service. These are the services:

```sh
su                 su, or su-l with --login
runuser            runuser, or runuser-l with --login
login              login, or remote with -h
sudo, sudoedit     sudo, or sudo-i with -i (sudoers(5) can change both)
passwd             passwd, and only the type password
chsh, chfn         the name of the command, and only auth and account
cron, crond        cron, without auth
atd                atd, without auth
sshd               sshd, or the PAMServiceName of sshd_config(5)
```

The rules of a service are in the file of its name in `/etc/pam.d`, or else in `/usr/lib/pam.d`. The name is always taken in small letters, for the file and for what the modules see. The file *other* has the rules for each service without a file, and for each type of which the service's own file has no rule. With neither, nobody gets in.

If neither folder is there, the rules are in `/etc/pam.conf`. Each line there starts with one word more, the name of the service.

## Rules

A rule is a line:

TYPE CONTROL MODULE \[ARGUMENT]...

A # starts a comment, and a backslash at the end of a line joins it with the next. An argument with blanks stands in brackets, \[like this one], where \\] is a bracket. The case of a type and of a word for a control does not matter.

The four types are:

- **`auth`**\
  Who the user is, mostly by a password. These rules also give the user credentials, such as more groups, before the session.

- **`account`**\
  Whether the account may be used now: whether it has expired, for example, or whether this is an hour for it.

- **`session`**\
  What happens when a session starts, and once more when it ends.

- **`password`**\
  How a new password is chosen. These rules run with [passwd(1)](passwd.md), and when an old password has run out.

A dash in front of a type, as in `-session`, says that the module may be missing on some systems. The log then does not name it. It still answers `module_unknown`.

The modules of a type run in the order of the rules, and the CONTROL of each one says what its answer does:

- **`required`**\
  It has to say yes. If it does not, the rules after it still run, and the answer at the end is no.

- **`requisite`**\
  The same, but a no ends the rules at once.

- **`sufficient`**\
  A yes ends the rules with a yes, unless a rule before said no. Anything else does not count.

- **`optional`**\
  Its answer counts only if no other rule has one that does.

- **`include`**\
  The next word is a file. Its rules of the same type take the place of this line.

- **`substack`**\
  The same, but what ends the rules of that file ends only those, and a jump does not leave them.

- **`[ANSWER=ACTION ...]`**\
  What each answer does. default stands for each answer that is not named.

A line `@include FILE` puts in the rules of all types of a file. A FILE is a name in `/etc/pam.d` or a whole path.

These are the actions:

- **`ok`**\
  A yes, unless a rule before said no.

- **`done`**\
  The same, and the rules end.

- **`bad`**\
  A no. The first one says why.

- **`die`**\
  The same, and the rules end.

- **`ignore`**\
  The answer does not count.

- **`reset`**\
  Everything before is forgotten.

- **`NUMBER`**\
  Leave out as many of the next rules. The answer itself does not count.

The answers are success, `open_err`, `symbol_err`, `service_err`, `system_err`, `buf_err`, `perm_denied`, `auth_err`, `cred_insufficient`, `authinfo_unavail`, `user_unknown`, maxtries, `new_authtok_reqd`, `acct_expired`, `session_err`, `cred_unavail`, `cred_expired`, `cred_err`, `no_module_data`, `conv_err`, `authtok_err`, `authtok_recover_err`, `authtok_lock_busy`, `authtok_disable_aging`, `try_again`, ignore, abort, `authtok_expired`, `module_unknown`, `bad_item`, `conv_again`, and incomplete.

If no answer counts, the answer is no. When a session ends, and when the credentials are given, the rules take the way that they took when the session began, and when the user was asked.

## When rules are damaged

Nobody gets in by a mistake in these files, and that includes root with su. So keep a root shell open while you change them, and try the change in another one.

`The ways back` are the programs that never read these files. [sulogin(8)](sulogin.md) asks for the password of root, holds it against shadow(5), and starts a shell. On Linux it is the login of the emergency mode, which `systemd.unit=emergency.target` on the kernel's command line starts. On any system, a terminal can have it in place of [login(1)](login.md), with a line for init such as `agetty --skip-login --login-program /sbin/sulogin tty6` that is there before it is needed. sshd with UsePAM no does not read them, and lets root in with a key. In that shell, repair the file, or move it away: then the rules of *other* count, and without the whole folder `/etc/pam.d`, `/usr/lib/pam.d`, and `/etc/pam.conf` each program decides by itself.

A service has no rules at all, and the program ends with "Critical error `-` immediate abort", if the file is there and cannot be read, is no regular file, is larger than 1 MiB, has a byte that is zero, ends in the middle of a line that goes on, names with `@include` a file that is not there, names itself, or has more than 10,000 rules. Files can name others 15 deep.

A rule with an unknown type, an unknown control, a wrong word in the brackets, or no module says no, whatever the module would answer. So does one that includes a file that is missing or damaged. The log has a line that starts with PAM about each of them.

## Programs in a session

su, runuser, login, and sudo stay behind the program in the session, close the session when that ends or is killed, and then end as it did. If they get a signal themselves, they end the program first. Only a SIGKILL to them leaves a session open.

The umask, the groups, the limits, and the variables of a session are those that its rules leave. `FAIL_DELAY` and UMASK in `/etc/login.defs` count only where a rule has `pam_faildelay` or `pam_umask`, `/etc/environment` only with `pam_env`, and [limits.conf(5)](limits.conf.5.md) only with `pam_limits`.

sshd keeps the session of a connection open until its last channel is closed, and cron and atd that of a job until its shell has ended. Nobody is there to answer a question of the modules of cron and atd, so a module that asks one says no.

## Files

- **`/etc/pam.d`**, **`/usr/lib/pam.d`**\
  The rules, a file for each service.

- **`/etc/pam.conf`**\
  The rules of a system without those folders.

- **`/var/log/auth.log`**\
  The lines of the modules, from [syslogd(8)](syslogd.md), with the facility authpriv.

## Related

[pam\_modules(8)](pam_modules.md), [google-authenticator(1)](google-authenticator.md), [faillock(8)](faillock.md), [pwquality.conf(5)](pwquality.conf.5.md), [limits.conf(5)](limits.conf.5.md), [su(1)](su.md), [runuser(1)](runuser.md), [login(1)](login.md), [sudo(8)](sudo.md), [sudoers(5)](sudoers.5.md), [passwd(1)](passwd.md), [sshd(8)](sshd.md), [cron(8)](cron.md), [atd(8)](atd.md), [sulogin(8)](sulogin.md)

[Manual page](../../userland/man/pages/man5/pam.d.5) · [All commands](README.md)
