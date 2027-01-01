<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/su.1. Do not edit it by hand. -->

# su

Run a shell or a command as another user.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 19 of its [20 test cases](../../userland/su/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: yes, without PAM · Breenix: yes

> [!NOTE]
> **Limits:** Without rules in [pam.d(5)](pam.d.5.md), the other files in `/etc/security` do not take effect. With them, their modules read them.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Configuration](#configuration) · [Exit status](#exit-status) · [Files](#files) · [Where it works](#where-it-works)

## Examples

Become root, with root's own environment.

```sh
su -
```

Run one command as another user.

```sh
su -c 'crontab -l' alice
```

## Usage

```
su [OPTION]... [-] [USER [ARGUMENT]...]
```

su asks for USER's password and runs a shell with USER's identity. Root is not asked. The prompt goes to standard error, and the password comes from standard input, which can be a pipe. An account without a password is refused, where Debian's su lets the caller in. Whoever knows root's password may become root, except on FreeBSD (see [Where it works](#where-it-works)): as in Debian, su does not look at the caller's groups, and it has no setting that limits it to a group such as wheel. Only root hears that USER does not exist. Anybody else is asked for a password, which is then wrong, where Debian's su says it at once.

Without `--login` the caller's directory and environment stay, apart from HOME, SHELL, USER, and LOGNAME. MAIL is always USER's file in `/var/mail`. For root, USER and LOGNAME stay too, except on Breenix. A root shell gets the PATH `/usr/sbin:/usr/bin:/sbin:/bin`, where the original keeps the caller's. With `--login`, the shell starts in USER's home with a fresh environment. Where su is installed with rights of its own, the variables that steer a loader or a library, such as `LD_LIBRARY_PATH`, LOCPATH, and TMPDIR, are left out.

The limits of the caller stay, except that nobody gets the caller's right to a better priority, no limit for the size of a file or of the address space stays, not even a hard one, and the soft limit for open files is 1024 again, if the hard one is not lower. Then [limits.conf(5)](limits.conf.5.md) says which limits USER has.

A command from `-c` runs in a session of its own, without a terminal to send input to. `--session-command` keeps the caller's session. `--pty` gives the command a terminal of its own.

su checks passwords hashed with SHA512 (`$6$`), SHA256, bcrypt, scrypt, MD5, DES, or the NT hash. For the yescrypt (`$y$`) that Debian's passwd writes, it needs another program, `/usr/libexec/yescrypt-hash`. With any other hash, su says that it cannot check the password, starts nothing, and records why. [passwd(5)](passwd.5.md) says more.

An expired or inactive account is refused, also when root asks. su says so after the right password, and not before. When the password of USER is due for a change, su asks for the current one and for a new one before it starts anything, also when root asks, as Debian's su does. An account without a password gets none this way: only root can set the first one, with passwd. Debian's su lets the next caller choose it. su warns in the days before a change is due, on standard output as in Debian.

A refusal is recorded before the delay, so ending su does not hide it.

Only root, and the keys of the terminal, can stop or end su with a signal. One that ends it at the question for the password first ends the line of the question. The shell that su started can be stopped like any other, with "suspend" or as a job. When a user puts [timeout(1)](timeout.md) in front of su, su goes on until the command ends. Within the command of `-c`, timeout works as usual.

### With the rules of PAM

Where a Linux or Breenix system has the folder `/etc/pam.d` or `/usr/lib/pam.d`, or the file `/etc/pam.conf`, the rules in [pam.d(5)](pam.d.5.md) say what the text above says for a system without them: who is asked for a password, whether an account without one gets in, whether an account may be used, and which limits, umask, groups, and variables the session has. The service is su, and su-l with `--login`. Debian installs such rules, and with them root is not asked and everybody else needs USER's password. A refusal takes as long as the rules say. A name that does not exist gives anybody but root the answer of a wrong password.

## Options

- **`-`**, **`-l`**, **`--login`**\
  Start a login shell with a fresh environment.

- **`-c`**, **`--command=COMMAND`**\
  Run COMMAND with the shell's `-c` option.

- **`--session-command=COMMAND`**\
  Like `-c`, but stay in the caller's session.

- **`-s`**, **`--shell=SHELL`**\
  Run SHELL instead of the one in the account. If `/etc/shells` does not list the account's shell, only root can change it: for others su says so and runs the account's.

- **`-m`**, **`-p`**, **`--preserve-environment`**\
  Keep HOME, SHELL, USER, LOGNAME, and PATH.

- **`-w`**, **`--whitelist-environment=LIST`**\
  With `--login`, also keep these variables (names separated by commas).

- **`-f`**, **`--fast`**\
  Pass `-f` to the shell.

- **`-g`**, **`--group=GROUP`**\
  Use this primary group (root only). With `-g` or `-G`, the user's own groups are left out.

- **`-G`**, **`--supp-group=GROUP`**\
  Use this supplementary group (root only, repeatable).

- **`-P`**, **`--pty`**\
  Run on a new pseudoterminal. When nobody reads the output any more, su stops the command and ends by SIGPIPE, also when its caller ignores that signal, with the modes of the terminal as they were. The original leaves them changed, and lets a command go on.

- **`-T`**, **`--no-pty`**\
  Do not create a pseudoterminal.

- **`-h`**, **`--help`**\
  Show this help and exit.

- **`-V`**, **`--version`**\
  Show version information and exit.

## Configuration

su reads these items from `/etc/login.defs` and then from `/etc/default/su`, whose values win.

- **`ENV_SUPATH`**, **`ENV_ROOTPATH`**, **`ENV_PATH`**\
  The PATH of root and of other users in a login shell. `ENV_SUPATH` wins over `ENV_ROOTPATH`.

- **`ALWAYS_SET_PATH`**\
  With yes, these items also set PATH without `--login`. With no, the default, they do not.

`FAIL_DELAY`, the seconds to wait after a refusal (2), and UMASK, come from `/etc/login.defs` alone. With rules in [pam.d(5)](pam.d.5.md), they count only where a rule has `pam_faildelay` or `pam_umask`.

UMASK is the umask of the shell, in octal. Without it the shell keeps the umask of su. An item `umask=NUMBER` between the commas of the user's comment field in `/etc/passwd` comes first. Where the primary group of a user other than root has the name of the user, the group then gets the bits of the owner in a umask that is not from that item: 022 becomes 002. [runuser(1)](runuser.md) leaves the umask as it is.

## Exit status

The status of the shell or command, 128 plus the signal number if a signal ended it, which su also says in words, 126 if it cannot run, 127 if it does not exist, or 1 if su itself failed.

## Files

- **`/var/log/auth.log`**\
  One record for each session and each refusal. A missing file is created with mode 0640. If the file cannot be written, as on a full disk, [syslogd(8)](syslogd.md) and the messages of the kernel, which [dmesg(1)](dmesg.md) shows, get the record, and su says so when it starts a session. A session whose record none of them takes does not start.

- **`/etc/environment`**, **`/etc/default/locale`**\
  Variables that su gives the shell or command, such as `LANG=en_US.UTF-8`, a line for each. The second file counts for more than the first, and both for more than the caller and than what su itself sets, PATH and HOME too, but not MAIL. A # starts a comment, and a backslash at the end of a line joins it with the next. Blanks at the end of a line do not count, which the original keeps. runuser does not read these files. With rules in [pam.d(5)](pam.d.5.md), the module `pam_env` reads them, and not su itself.

- **`/etc/security/limits.conf`**, **`/etc/security/limits.d/*.conf`**\
  The limits of the session, and how many sessions USER can have. With too many, su says so and ends with 1. See [limits.conf(5)](limits.conf.5.md).

- **`/etc/pam.d/su`**, **`/etc/pam.d/su-l`**\
  The rules, if this system has any. See [pam.d(5)](pam.d.5.md).

## Where it works

On macOS su refuses at the start with status 1. Passwords and sessions belong to Apple's own login system there. Use Apple's su(1).

FreeBSD has its accounts in `/etc/master.passwd`, and su checks the password there. It knows the hashes of crypt(3): SHA512, SHA256, bcrypt, MD5, and DES. An account that pw(8) has locked (\*LOCKED\*), or whose time in the field expire is over, is refused as expired, also when root asks and also after a right password. A password whose time in the field change is over has to be changed first.

Only members of the group wheel, the one with the number 0, can become root there, as with FreeBSD's own su. That is everybody whom group(5) names in it, and everybody whose own group in [passwd(5)](passwd.5.md) it is. The groups that the process has do not count. Every account with the user ID 0 is root, so toor is too. Anybody else is refused without a question for the password, and with the same words whatever is wrong. Root needs no group. When two accounts have one user ID and only the second of them in master.passwd(5) is in wheel, su takes the caller for the first, and refuses.

On FreeBSD this su does not ask PAM, and does not read `/etc/pam.d/su`, where FreeBSD's own su has its rules. The rule for wheel is part of this su and cannot be turned off. Nothing else in `/etc/pam.d` or `/etc/login.access` counts here, so a second factor, or a rule for another group, that is set there does not hold for this su.

The class of the user in login.conf(5) sets the limits, the priority, the umask, the environment, and the PATH. There is no `/etc/login.defs`, no `/etc/default`, and no [limits.conf(5)](limits.conf.5.md) at first. If they are there, they count as above, and the class counts before UMASK.

[Manual page](../../userland/man/pages/man1/su.1) · [All commands](README.md)
