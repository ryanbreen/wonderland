<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ftpd.8. Do not edit it by hand. -->

# ftpd

Serve FTP file transfers.

Compared with **GNU Inetutils 2.6**, the version in Debian 13, in all of its [4 test cases](../../userland/ftpd/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
ftpd [-D] [-A] [-l [-l]]
```

By default, serve one TCP connection passed on standard input by [inetd(8)](inetd.md). The service is disabled on installation. FTP sends passwords and file contents in clear text.

Serving needs Breenix, whose accounts and login records ftpd uses. On other systems ftpd only checks its command line. It then reports that it cannot serve, and exits with status 1.

## Options

- **`-D`**, **`--daemon`**\
  Detach and accept connections on the IPv4 ftp service port (default 21). Allow 32 sessions in total and eight per source address. Further connections receive 421.

- **`-A`**, **`--anonymous-only`**\
  Refuse ordinary accounts. Anonymous access requires the dedicated FTP account. Its home becomes the session root before the worker takes its identity. Use a separate directory. The home and its parents must be owned by UID zero and closed to group and other writes. The account must have an allowed shell, an unexpired account, and nonzero user and group IDs.

- **`-l`**, **`--logging`**\
  Send successful and refused logins to syslog with the FTP facility. Repeat to log file operations and paths, where the log socket is available.

## Limits

Control lines can contain up to 4096 bytes including the line ending. Login has a one-minute deadline. After login, control reads time out after 15 minutes of inactivity. Data connections time out after 60 seconds of inactivity. File data and directory listings are streamed. The access denial list is limited to one MiB.

These options of the original are missing, and are refused: `-4`, `-6`, `-a`, `-d`, `-p`, `-q`, `-t`, `-T`, `-u`, and `--non-rfc2577`. The server uses IPv4 with `-D`, never names its version, and does not tell a client whether an account exists.

## Access

Use the login account database. Refuse expired passwords, disabled accounts, and names in `/etc/ftpusers`. The presence of `/etc/nologin` prevents logins. Remote administrative login follows `/etc/login.defs`. The session monitor records logins in utmp, wtmp, and lastlog, and refusals in btmp. File commands run with the account's groups and identity.

## Transfers

The initial representation is network ASCII. TYPE I selects binary. Use PORT, EPRT, PASV, or EPSV before a transfer. Both ends of the data connection must match the control peers. Active destinations must use unprivileged ports. EPSV ALL disables the other setup commands.

Use RETR, STOR, or APPE to transfer files, and LIST, NLST, or MLSD for directories. REST accepts a byte offset for the next binary RETR or STOR. LIST and NLST prefer literal names. Otherwise they accept brace alternatives, a leading tilde for the login directory, and \*, ?, and bracket patterns in path components. Expansion allows 4096 alternatives and intermediate paths combined. Leading flags are accepted and ignored, including sorting and recursion requests.

During a transfer, STAT reports the byte count and ABOR ends the transfer while keeping the session open. At other times, STAT reports session or file status, or lists a directory on the control connection. SIZE, MDTM, and MLST report metadata. FEAT lists supported extensions.

## Related

[ftp(1)](ftp.md), [login(1)](login.md), [inetd(8)](inetd.md), RFC 959, RFC 2428, and RFC 3659.

[Manual page](../../userland/man/pages/man8/ftpd.8) · [All commands](README.md)
