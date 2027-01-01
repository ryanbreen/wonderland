<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ftpd.8. Do not edit it by hand. -->

# ftpd

Serve FTP file transfers.

Compared with **GNU Inetutils 2.6**, the version in Debian 13, in all of its [5 test cases](../../userland/ftpd/suite).

**Where it works:** Linux: yes · macOS: only anonymous clients · FreeBSD: yes, without PAM · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Access](#access) · [Commands](#commands) · [Files](#files) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Serve all users from [inetd(8)](inetd.md), with a line in `/etc/inetd.conf`:

```sh
ftp stream tcp nowait root /usr/sbin/ftpd ftpd -l
```

Give everyone the files in `/srv/ftp`, and nobody anything else:

```sh
useradd -r -d /srv/ftp -s /usr/sbin/nologin ftp
mkdir -p /srv/ftp/pub
sed -i -e '/^ftp$/d' -e '/^anonymous$/d' /etc/ftpusers
ftpd -D -A -l
```

## Usage

```
ftpd [-46AdDlq] [-a default] [-p[FILE]] [-t SECONDS] [-T SECONDS] [-u MODE]
```

ftpd lets the users of this system, or anyone at all, list, fetch, and store files over FTP. It serves the one connection that [inetd(8)](inetd.md) passes on standard input. With `-D` it waits for connections itself. Nothing starts it on installation.

FTP sends passwords and file contents in clear text. On a network that you do not trust, use [scp(1)](scp.md) or [sftp(1)](sftp.md).

## Options

- **`-4`**, **`--ipv4`**\
  With `-D`, listen on IPv4 only.

- **`-6`**, **`--ipv6`**\
  With `-D`, listen on IPv6 only. Without `-4` and `-6`, or with both, listen on both.

- **`-a`**, **`--auth=default`**\
  Check passwords in the account files. This is what ftpd always does, and `default` is the only value.

- **`-A`**, **`--anonymous-only`**\
  Refuse every account but the anonymous one.

- **`-d`**, **`--debug`**\
  Log each command and each reply, and no password.

- **`-D`**, **`--daemon`**\
  Detach, and accept connections on the `ftp` port of services(5), which is 21.

- **`-l`**, **`--logging`**\
  Log each connection, login, and refused login. Given twice, log each file that is fetched, stored, renamed, or deleted too, and each directory that is made or removed. The facility of syslog(3) is `LOG_FTP`.

- **`--non-rfc2577`**\
  Tell a client at once whether an account can log in. Without it, a password is asked for every name, so that nobody can find out which accounts there are.

- **`-p[FILE]`**, **`--pidfile[=FILE]`**\
  With `-D`, write the process ID to *FILE* in place of `/run/ftpd.pid`. Without *FILE*, write it nowhere.

- **`-q`**, **`--no-version`**\
  Do not tell a client the version of ftpd or of the system.

- **`-t SECONDS`**, **`--timeout=SECONDS`**\
  End a session after this much silence. The default is 900. Zero is no limit.

- **`-T SECONDS`**, **`--max-timeout=SECONDS`**\
  The longest silence that a client can ask for with SITE IDLE. The default is 7200. A session starts with no longer one either, unless `-t` is 0. Zero lets a client ask for nothing, and sets no limit.

- **`-u MODE`**, **`--umask=MODE`**\
  The file mode creation mask of each session, in octal. The default is 027.

- **`-?`**, **`--help`**\
  Print help.

- **`--usage`**\
  Print the options in short.

- **`-V`**, **`--version`**\
  Print the version.

## Access

An account can log in with its password when all of this is true:

- `/etc/ftpusers` does not name it.
- Its shell is in `/etc/shells`.
- It has a password, and neither the password nor the account has expired.
- It is not root, or `ROOT_LOGIN` in login.defs(5) lets root log in. Without that item, root can log in on Linux and cannot on Breenix. To keep root out, name it in `/etc/ftpusers`.

The session then runs with the user ID and the groups of the account, and starts in its home. If `/etc/ftpchroot` names the account, its home is the root of the session. The names of users and groups in lists, and the homes that `~USER` stands for, then come from `etc/passwd` and `etc/group` below that root. Without them, lists show numbers.

Someone who gives the name `anonymous` or `ftp` gets the account `ftp`, with any password, if there is such an account and `/etc/ftpusers` names neither. The home of that account is the root of the session. On macOS the account is `anonymous`, because the `ftp` there is Apple's own, and its home cannot be changed.

Nobody but root may be able to change a directory above a home that becomes a root. The home itself has to belong to root or to the account. Otherwise ftpd refuses the session, and logs why.

A login has to be complete after two minutes. After five wrong passwords, ftpd closes the connection. With `-D`, it serves up to 128 sessions at once, and up to 32 from one client, which is an IPv4 address or an IPv6 network of 64 bits. Others get the reply 421.

On Linux and Breenix, utmp, wtmp, and lastlog have each login, and btmp has each refused one.

## Commands

A session starts in ASCII, which sends each line end as a carriage return and a line feed. TYPE I turns that off, and most clients send it themselves.

```
USER PASS QUIT              log in, and end the session
CWD CDUP PWD                move between directories
LIST NLST MLSD              list files over a data connection
STAT MLST SIZE MDTM         tell about a file over the control connection
RETR STOR APPE STOU         fetch, store, append, and store as a new file
REST                        start the next RETR or STOR at an offset
RNFR RNTO DELE MKD RMD      change names and directories
PORT EPRT LPRT              the client waits for the data connection
PASV EPSV LPSV              the server waits for it
TYPE MODE STRU ALLO         how data is sent
ABOR STAT                   stop a transfer, and ask how far it is
FEAT OPTS HELP SYST NOOP    ask about the server
SITE CHMOD, HELP, IDLE, UMASK
```

XCWD, XCUP, XPWD, XMKD, and XRMD are other names of CWD, CDUP, PWD, MKD, and RMD.

LIST, NLST, and STAT take a name, a pattern with `*`, `?`, `[abc]`, or `{a,b}`, and `~` for a home. All three take these options of [ls(1)](ls.md) as well: 1ACFLRSTWacdfgiklmnopqrstux.

Both ends of a data connection have to be the two hosts that talk already.

## Files

- **`/etc/ftpusers`**\
  The accounts that cannot log in, one on a line.

- **`/etc/ftpchroot`**\
  The accounts that see only their home, one on a line.

- **`/etc/ftpwelcome`**\
  What a client reads before it logs in.

- **`/etc/motd`**\
  What a client reads after it. An anonymous session, and one of an account in `/etc/ftpchroot`, reads the file below its own root.

- **`/etc/nologin`**\
  If this file exists, ftpd shows it to each client and closes the connection.

- **`/run/ftpd.pid`**\
  The process ID of a server that `-D` started. On macOS and FreeBSD it is `/var/run/ftpd.pid`.

## Exit status

- **`0`**\
  The client ended the session, or ftpd did, after the fifth wrong password or for `/etc/nologin`. With `-D`, the server started. When it then cannot listen, because the port is taken, only the log says so.

- **`1`**\
  The connection was lost, or timed out, or there is none, or the command line has an argument that is no option.

- **`64`**\
  An option or its value is wrong.

## Limits

On macOS, ftpd serves only the anonymous account, because the passwords there are not in files that it reads. It answers every other name with 530. On FreeBSD it checks passwords in `/etc/master.passwd`, as [login(1)](login.md) says under HOSTS, and has no PAM.

A yescrypt password needs another program, `/usr/libexec/yescrypt-hash`, as [passwd(5)](passwd.5.md) tells. Without it, such a login is refused, and the log says why.

Where ftpd differs from GNU Inetutils:

- `-a pam` is refused, because ftpd has no PAM. So is any other value but `default`, which the original takes.
- `-6` is IPv6 only. The original takes IPv4 connections with it too.
- `-t` and `-T` refuse a value that is not a number. The original takes 0 for it.
- `-u` refuses a mode above 777. The original takes its last three digits.
- LIST with the options f and l shows the mode, the links, the blocks, and the date of each file. The original has no values for them there.
- An account whose password has expired is refused.
- REST to an offset after the end of the file is refused, by STOR because the original leaves a hole there, and by RETR because the original sends nothing and reports success. APPE always adds at the end.
- An upload that gets no data connection, or that is stopped before any data has come, leaves the file as it was. The original empties it.
- Every command gets a reply. The original leaves some without one, such as an unknown command after a TYPE without a value.
- CWD without a name goes to the home of the account. The original goes to /.
- ABOR and STAT work in a transfer whether a client marks them as urgent or not.

The security commands of RFC 2228, such as AUTH and PROT, are answered with 502, as the original answers them. So there is no FTP over TLS. ACCT, SMNT, REIN, and the mail commands are answered so too.

A command can have 4096 bytes. All its patterns together can have 4096 alternatives in braces and directories on their way. They can name all files of the first directory that they look into, and 20000 more, and can look at a million names in the other directories.

## Related

[ftp(1)](ftp.md), [inetd(8)](inetd.md), login.defs(5), RFC 959, RFC 1639, RFC 2389, RFC 2428, RFC 2577, and RFC 3659.

[Manual page](../../userland/man/pages/man8/ftpd.8) · [All commands](README.md)
