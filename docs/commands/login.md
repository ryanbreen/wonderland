<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/login.1. Do not edit it by hand. -->

# login

Start a session.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 1 of its [2 test cases](../../userland/login/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: yes, without PAM · Breenix: yes

> [!NOTE]
> **Limits:** Without rules in [pam.d(5)](pam.d.5.md), the other files in `/etc/security` do not take effect. With them, their modules read them.
>
> When nobody answers any more, as at the end of the input, login ends, also with tries left.

## Usage

```
login [-p] [-s SHELL] [-h HOST] [-H] [[-f] USER]
```

login asks for a password, checks the account, and replaces itself with the account's shell. It is started by getty as root. Its exit status is then the shell's, where Debian's login waits for the shell and ends with 0.

A refusal prints the same line whatever the reason, after the delay that `FAIL_DELAY` sets. The reason goes to the authentication log, or to [syslogd(8)](syslogd.md) if that cannot be written. An account whose password is due for a change must type it again and choose another one, also with `-f`. With `-f`, one without a password is refused then, because only root can set the first one. login warns in the days before that. An expired or inactive account is told so after the right password. One without a password is refused, where Debian's login lets it in. Root logs in on the console, and on other lines unless `ROOT_LOGIN` in `/etc/login.defs` is no.

login checks passwords hashed with SHA512 (`$6$`), SHA256, bcrypt, scrypt, MD5, DES, or the NT hash. For the yescrypt (`$y$`) that Debian's passwd writes, it needs another program, `/usr/libexec/yescrypt-hash`. Any other hash is refused, and the log says so. While an account here has such a hash, a refusal of any name says that login cannot check some passwords. [passwd(5)](passwd.5.md) says more.

A file named `.hushlogin` in the home directory leaves out the last login time and the message of the day. The line about the last login is ours. Debian's login prints one about the kernel instead, and another one if there is mail, and sets `MOTD_SHOWN` for the shell. This one does none of the three.

While `/etc/nologin` exists, only root can log in. Everyone gets the text of the file, and only root is asked for a password, so the answer does not tell whether a name exists.

TERM stays the caller's. Without one it is dumb, or breenix on a Breenix system.

### The terminal of a session

Where login waits for the shell, as the next two parts and the end of this one say, the shell leads a session of its own on the terminal, as with Debian's login. The keys that stop or end a job reach what the shell runs, and not login. Until the shell has the terminal, only root can open it.

When the line hangs up, the shell and its jobs get SIGHUP. login watches the line itself, so a shell that takes no notice gets SIGKILL after 2 seconds, as it does after SIGTERM or SIGHUP for login. In each case login then closes the session, and writes the logout to utmp and wtmp. A job that ignores the hang-up on purpose, as with [nohup(1)](nohup.md) or [setsid(1)](setsid.md), can go on, but the line and the session are free.

A terminal that another session has goes over to the shell if login has the right to take it (`CAP_SYS_ADMIN` on Linux). Without that right the shell starts without a terminal of its own, and so without job control, as with Debian's login, and the terminal keeps its owner.

If root starts login in a shell, login always waits on Linux and Breenix, and the new shell stays in the session of that one, which goes on afterwards. The owner and the mode of the terminal, and its record in utmp, are then what they were before.

### The folder of a session

On Linux and Breenix the user gets the folder `/run/user/UID` with the first session, which `XDG_RUNTIME_DIR` names. Programs have sockets and other files there that last no longer than a session. Nobody else gets in, and it is gone after the last session, whether that came from login or from [sshd(8)](sshd.md). It is a file system of its own in memory, with room for a tenth of the memory and a file for each 4096 bytes of that, so no user can fill `/run` for the others. No file in it is a device or has the rights of its owner. For it login waits for the shell. Where the program behind systemd's logind or elogind runs, that one makes the folder, and login leaves it alone.

Where login may not mount, as in many containers, it is a plain folder in `/run`, and shares the room there. What somebody has mounted in such a folder stays, with its files, and the folder too until that is gone. A first session that finds something there that it cannot remove has no folder.

### With the rules of PAM

Where a Linux or Breenix system has the folder `/etc/pam.d` or `/usr/lib/pam.d`, or the file `/etc/pam.conf`, the rules in [pam.d(5)](pam.d.5.md) say who gets in, and what a session gets, in place of what the text above says: the checks of the password and the account, `/etc/nologin`, the message of the day, mail, the last login, the variables, the limits, and the umask. The service is login, and remote with `-h`. login then waits for the shell, closes the session when it ends, and ends with 0.

Without a USER, login asks for the name itself, before it asks the first module, which then has the name. When nobody answers there, login ends without asking any module.

## Options

- **`-p`**\
  Keep the environment, with HOME, where the shell then starts.

- **`-f`**\
  Do not ask for a password. An expired or inactive account is refused all the same. `/etc/nologin` does not count then, as with Debian's login.

- **`-h HOST`**\
  Record HOST as where the user comes from. As with Debian's login, such a session gets nothing of `/etc/environment`, `/etc/default/locale`, and the message of the day by itself. The rules for it are those in `/etc/pam.d/remote`.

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

- **`/run/user`**\
  A folder for each user with a session. `/run/user-sessions` says whose sessions still last.

- **`/var/log/btmp`**\
  Refused attempts. Only root can read this file.

- **`/etc/environment`**, **`/etc/default/locale`**\
  Variables for each session, such as `LANG=en_US.UTF-8`, a line for each, as [su(1)](su.md) reads them. They count for more than the caller's and than what login itself sets, except MAIL. A session with `-h` does not get them. With rules in [pam.d(5)](pam.d.5.md), the module `pam_env` reads them, and not login itself.

- **`/etc/nologin`**\
  Keeps out everyone but root, and says why.

- **`/etc/security/limits.conf`**, **`/etc/security/limits.d/*.conf`**\
  The limits of the session, and how many the user can have. With too many, login says so and ends with 1. See [limits.conf(5)](limits.conf.5.md).

- **`/etc/pam.d/login`**, **`/etc/pam.d/remote`**\
  The rules, if this system has any. See [pam.d(5)](pam.d.5.md).

## Where it works

On macOS login refuses at the start with status 1. Passwords and sessions belong to Apple's own login system there. Use Apple's login(1).

On FreeBSD login is `/usr/bin/login`, and [getty(8)](getty.md) and [telnetd(8)](telnetd.md) here start that one. It checks passwords in `/etc/master.passwd`, as [su(1)](su.md) says under [Where it works](#where-it-works). It does not ask PAM there: nothing in `/etc/pam.d` counts, and neither does `/etc/login.access`.

The class of the user in login.conf(5) sets the limits, the priority, the umask, the environment, and the PATH, and login heeds what it says of the times and the terminals of a login (times.allow, times.deny, ttys.allow, and ttys.deny), of the hosts (host.allow and host.deny), and of the file nologin. login does not look up the name of a host: a name in host.allow lets in nobody, and one in host.deny keeps out everybody who comes from another host. The file that keeps out everyone but root is `/var/run/nologin`, and the class can say ignorenologin. Root logs in on a terminal that ttys(5) calls secure.

A session is recorded in utmpx(5) with pututxline(3), for the system's [w(1)](w.md) and [last(1)](last.md) too. There is no place for a refused attempt, so only `/var/log/auth.log` has it.

[Manual page](../../userland/man/pages/man1/login.1) · [All commands](README.md)
