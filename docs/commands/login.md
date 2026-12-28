<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/login.1. Do not edit it by hand. -->

# login

Start a session.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 1 of its [2 test cases](../../userland/login/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: cannot check the system's passwords · Breenix: yes

> [!NOTE]
> **What's missing:** PAM. New passwords get a SHA-512 hash. The yescrypt hashes that Debian makes are checked only on Linux, with the system's libcrypt, and not in a [static build](../../README.md#passwords-and-static-binaries).
>
> **Limits:** The other files in `/etc/security` do not take effect.

## Usage

```
login [-p] [-s SHELL] [-h HOST] [-H] [[-f] USER]
```

login asks for a password, checks the account, and replaces itself with the account's shell. It is started by getty as root. Its exit status is then the shell's, where Debian's login waits for the shell and ends with 0.

A refusal prints the same line whatever the reason, after the delay that `FAIL_DELAY` sets. The reason goes to the authentication log. An account whose password is due for a change must type it again and choose another one, also with `-f`. With `-f`, one without a password is refused then, because only root can set the first one. login warns in the days before that. An expired or inactive account is told so after the right password. One without a password is refused, where Debian's login lets it in. Root logs in on the console, and on other lines unless `ROOT_LOGIN` in `/etc/login.defs` is no.

login checks passwords hashed with SHA512 (`$6$`), SHA256, bcrypt, scrypt, MD5, DES, or the NT hash in every build. Only a Linux build that is not static also checks the yescrypt (`$y$`) that Debian's passwd writes, with the system's libcrypt. Any other hash is refused, and the log says so. While an account here has such a hash, a refusal of any name says that login cannot check some passwords. [passwd(5)](passwd.5.md) says more.

A file named `.hushlogin` in the home directory leaves out the last login time and the message of the day. The line about the last login is ours. Debian's login prints one about the kernel instead, and another one if there is mail, and sets `MOTD_SHOWN` for the shell. This one does none of the three.

While `/etc/nologin` exists, only root can log in. Everyone gets the text of the file, and only root is asked for a password, so the answer does not tell whether a name exists.

TERM stays the caller's. Without one it is dumb, or breenix on a Breenix system.

## Options

- **`-p`**\
  Keep the environment, with HOME, where the shell then starts.

- **`-f`**\
  Do not ask for a password. An expired or inactive account is refused all the same. `/etc/nologin` does not count then, as with Debian's login.

- **`-h HOST`**\
  Record HOST as where the user comes from. As with Debian's login, such a session gets nothing of `/etc/environment`, `/etc/default/locale`, and the message of the day, unless there is a file `/etc/pam.d/remote`. Of that file only its presence counts here.

- **`-H`**\
  Leave the host name out of the login prompt.

- **`-s`**, **`--shell=SHELL`**\
  Run SHELL instead of the one in the account.

- **`--help`**\
  Show this help and exit.

- **`-V`**, **`--version`**\
  Show version information and exit.

## Configuration

These items in `/etc/login.defs` change what login does.

- **`FAIL_DELAY`**, **`LOGIN_RETRIES`**, **`LOGIN_TIMEOUT`**\
  Seconds to wait after a refusal (2), attempts before login ends (3), and seconds for the whole login (60).

- **`ROOT_LOGIN`**, **`UMASK`**\
  Whether root may log in away from the console (yes, and on Breenix no), and the umask of the session, as in [su(1)](su.md).

- **`TTYGROUP`**, **`TTYPERM`**\
  The group of the terminal during the session, as a name or a number (tty), and its mode in octal (0620).

- **`MOTD_FILE`**, **`MOTD_FIRSTONLY`**, **`HUSHLOGIN_FILE`**\
  Files to print, separated by colons, whether to stop after the first, and the file that makes a login quiet.

- **`ENV_PATH`**, **`ENV_SUPATH`**, **`ENV_ROOTPATH`**, **`LOGIN_ENV_SAFELIST`**\
  The PATH of a user and of root, where `ENV_ROOTPATH` wins over `ENV_SUPATH`, and variables to keep, separated by commas.

- **`LOGIN_KEEP_USERNAME`**, **`LOGIN_PLAIN_PROMPT`**\
  Ask for a password again without asking for the name, and leave the host name out of the prompt.

- **`LASTLOG_UID_MAX`**, **`LOG_UNKFAIL_ENAB`**\
  The highest user ID to keep in lastlog, and whether an unknown name is written to btmp as typed.

## Files

- **`/run/utmp`**, **`/var/log/wtmp`**\
  The sessions that are open, and their history.

- **`/var/log/btmp`**\
  Refused attempts. Only root can read this file.

- **`/etc/environment`**, **`/etc/default/locale`**\
  Variables for each session, such as `LANG=en_US.UTF-8`, a line for each, as [su(1)](su.md) reads them. They count for more than the caller's and than what login itself sets, except MAIL. A session with `-h` gets them only if there is a file `/etc/pam.d/remote`.

- **`/etc/nologin`**\
  Keeps out everyone but root, and says why.

- **`/etc/security/limits.conf`**, **`/etc/security/limits.d/*.conf`**\
  The limits of the session, and how many the user can have. With too many, login says so and ends with 1. See [limits.conf(5)](limits.conf.5.md).

## Where it works

On macOS login refuses at the start with status 1. Passwords and sessions belong to Apple's own login system there. Use Apple's login(1).

[Manual page](../../userland/man/pages/man1/login.1) · [All commands](README.md)
