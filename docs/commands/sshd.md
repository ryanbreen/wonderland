<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sshd.8. Do not edit it by hand. -->

# sshd

Serve SSH logins, commands, file transfers, and forwarding.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in 40 of its [41 test cases](../../userland/sshd/suite).

**Where it works:** Linux: yes · macOS: only checks its settings · FreeBSD: only checks its settings · Breenix: yes

> [!NOTE]
> **What's missing:** Logins with passwords or security keys, root logins, and X11 forwarding. It warns about a setting that it cannot carry out, or refuses to start with it. [Limits](#limits) has more.

> [!WARNING]
> This server has had no outside audit. Do not rely on it to protect secrets, and do not put it in place of the system's own.

**On this page:** [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Configuration](#configuration) · [Exit status](#exit-status) · [Files](#files) · [Related](#related)

## Usage

```
sshd [-46DeGqTtV] [-C CONNECTION] ... [-c CERTIFICATE] ... [-E LOG] [-f CONFIG]
     [-g TIME] [-h HOST_KEY] ... [-o LINE] ... [-p PORT] ...
```

sshd accepts SSH version 2 connections. As the account that logged in, it runs shells, commands, and the sftp subsystem, and it forwards connections. A connection can have many sessions at once, as with ControlMaster of OpenSSH's ssh. It reads its settings from `/etc/ssh/sshd_config`, or from the file named with `-f`, and then the options on its command line, which win.

Logins use public keys and certificates only. The client must prove it holds an Ed25519, ECDSA, or RSA key listed in the account's `~/.ssh/authorized_keys`, in the files that AuthorizedKeysFile names, or by AuthorizedKeysCommand, or one with a certificate of an authority that these lines or TrustedUserCAKeys name. There are no keys of security devices. There is no password or keyboard-interactive login, unknown users are refused, and root does not log in. The account must also pass the checks login makes: the account must not be expired, and its shell must be listed in `/etc/shells`. While `/etc/nologin` exists, nobody logs in, and clients show its text.

A command request runs as the account's shell with `-c` and the client's command string, byte for byte; a command containing a NUL byte is refused with status 1. A program begins with the usual action for every signal, and with none held back.

A session with a terminal gets a pseudoterminal owned by the account, and it is recorded in utmp, wtmp, and lastlog while it runs. A connection that ends without a key the account authorizes is recorded in btmp. Each session start is logged in `/var/log/auth.log`.

A connection has two minutes to log in, or the time that LoginGraceTime gives. MaxStartups limits how many connections may be waiting to. An address whose logins fail again and again is refused for a while, as PerSourcePenalties says.

Without `-D`, sshd binds its listeners, prepares its host key, and then detaches into a new session, so the command returns once they are ready. An address that it cannot listen on is reported, and sshd goes on with the others, if there are any. The detached server works in / with `/dev/null` for its standard input, output, and error, so without `-E` its log is discarded. A service manager that supervises the server runs it with `-D`.

The file of PidFile has the process ID of the server while it runs. SIGTERM and SIGQUIT end the server, and it takes the file away. Connections that are open then go on.

At SIGHUP sshd starts itself again, with the same arguments and process ID, and so it reads its configuration again and takes a new program that was installed in its place. Connections that are open go on with the old configuration, and those that have not logged in yet still count for MaxStartups and PerSourceMaxStartups. The penalties of PerSourcePenalties are forgotten. For a moment nobody can connect. sshd writes PidFile again. With a mistake in the configuration the server ends, says why in its log, and leaves no PidFile, as OpenSSH's does, so check the file with `-t` first. When the program, or without `-D` the folder in which sshd was started, is no longer there under its name, the server says so in its log, and goes on with its old settings. Names of files in the arguments that do not begin with / still work after SIGHUP. OpenSSH's sshd ends with such a name, unless `-D` keeps it in its folder.

Serving connections needs Linux or Breenix, and root. On other systems sshd reads its options, configuration, and host keys, and only `-t`, `-T`, and `-G` are useful.

The server names itself `OpenSSH_compatible_Wonderland` to its clients. Some clients use a part of the protocol only with a server whose name begins with OpenSSH: [ssh(1)](ssh.md) then says when nobody reads the output of a command any more, so that ssh HOST yes | head `-1` ends.

A session has `SSH_CLIENT` and `SSH_CONNECTION` in its environment, which name the client's address and port and the server's, and with a terminal `SSH_TTY`. With the client's agent it has `SSH_AUTH_SOCK`, a socket in a directory of the account's own below `/tmp`, which lasts as long as the connection. The variables in `/etc/environment` and `/etc/default/locale`, such as `LANG=en_US.UTF-8`, are in it too, and count for more than those that the client sends. [su(1)](su.md) says how these files are read.

### SFTP

The SFTP server is part of sshd, and serves version 3 of the protocol. The words after internal-sftp in [sshd\_config(5)](sshd_config.5.md) are its options, which are those of [sftp-server(8)](sftp-server.md). Of the extensions that [sftp(1)](sftp.md) and [scp(1)](scp.md) of OpenSSH use, it has posix-rename, which replaces a file, statvfs, fstatvfs, hardlink, fsync, lsetstat, limits, expand-path, copy-data, home-directory, and users-groups-by-id. The long name of a file has the form of a line of ls `-l`. A request for a symbolic link has the target first, as with OpenSSH's server, and not the link, as the draft of the protocol has it.

### Forwarding

sshd connects to hosts, ports, and Unix sockets for the client (ssh `-L`, `-D`, and `-W`), listens on ports and Unix sockets for it (ssh `-R`), and leads programs to its agent (ssh `-A`). It does all of that as the account. [sshd\_config(5)](sshd_config.5.md) and the options of a key say what is allowed. The file of a Unix socket stays when its forwarding ends, as with OpenSSH. sshd forwards no X11 connections and makes no tunnels.

### authorized\_keys

A line of the file is the type of a key, the key, and a comment. Options can stand in front, with commas between them:

- **`command="COMMAND"`**\
  Run COMMAND in place of what the client asks for, which is in `SSH_ORIGINAL_COMMAND`. ForceCommand counts for more.

- **`from="LIST"`**\
  Only for clients whose address the list has. Its names of hosts match nothing.

- **`expiry-time="TIME"`**\
  Only before this time, YYYYMMDD\[Z] or YYYYMMDDHHMM\[SS]\[Z].

- **`no-pty`**, **`no-port-forwarding`**, **`no-agent-forwarding`**\
  No terminal, no forwarding of ports and Unix sockets, or none of the agent.

- **`restrict`**\
  All three of them. pty, port-forwarding, and agent-forwarding after it allow one again.

- **`cert-authority`**\
  The key is one of an authority, and logs in who has a certificate of it. The certificate must have the name of the user, or no names at all.

- **`principals="LIST"`**\
  With cert-authority: the names of which the certificate must have one, in place of the name of the user. A line that has it without cert-authority logs nobody in.

- **`permitopen="HOST:PORT"`**, **`permitlisten="[HOST:]PORT"`**\
  The only places that a forwarding may lead to, or listen on. Each can be there several times. They count beside PermitOpen and PermitListen. A key with permitopen connects to no Unix socket, and one with permitlisten listens on none. OpenSSH does the same for permitopen only.

no-user-rc, no-X11-forwarding, user-rc, and X11-forwarding change nothing, because sshd has neither, and so do no-touch-required, verify-required, and tunnel. environment has no effect, as with the default of PermitUserEnvironment. A line with an unknown option is left out. What a certificate limits counts beside the options of its line. When both name a command, it must be the same, or nobody logs in.

## Options

- **`-4`**, **`-6`**\
  Use IPv4 or IPv6 addresses only, whatever AddressFamily says.

- **`-C CONNECTION`**\
  With `-T`, print the configuration for a connection: parts with commas between them, of `user=NAME`, `host=NAME`, `addr=ADDRESS`, `laddr=ADDRESS`, `lport=PORT`, `rdomain=NAME`, and invalid-user. It can be repeated. Match lines that ask for LocalPort need lport.

- **`-c CERTIFICATE`**\
  Show clients this certificate of a host key, as a HostCertificate line does. It can be repeated, once for each host key.

- **`-D`**\
  Stay in the foreground instead of detaching.

- **`-E LOG`**\
  Add the log to the end of the file LOG, which only its owner can read if it is new. What is wrong with an option, and a CONFIG that cannot be opened, still go to standard error.

- **`-e`**\
  Write the log to standard error. Without `-E`, the log always goes there, so this option has no further effect.

- **`-f CONFIG`**\
  Read CONFIG instead of `/etc/ssh/sshd_config`. A missing CONFIG is an error. A missing default file leaves every setting at its default.

- **`-G`**\
  Print the configuration as `-T` does, without a look at the host keys.

- **`-g TIME`**\
  How long a connection may take to log in, in place of LoginGraceTime.

- **`-h HOST_KEY`**\
  Read a host key from `HOST_KEY`, an Ed25519, ECDSA, or RSA key without a password, in the format of OpenSSH or in PEM. To serve with it, the file must be a regular file, not a symbolic link, owned by root or the account sshd runs as, and no other user may read or write it; its directory must be owned by one of those two and writable by no one else. `-t` checks only that the caller's own key is not readable by others. `-h` can be repeated, and replaces the HostKey lines of the configuration. Of several keys of one type, clients see the first. sshd names the others in its log.

- **`-o LINE`**\
  A line as in the configuration file, which counts before those of the file. Match lines are not allowed. It can be repeated.

- **`-p PORT`**\
  Listen on PORT instead of the ports of the Port lines. It can be repeated. An address with a port of its own keeps it.

- **`-q`**\
  Say nothing about the configuration and the host keys. The status is the same.

- **`-T`**\
  Check the configuration and the host keys, print each setting with what the server does, and exit. A setting that only shapes a feature that the server lacks is left out.

- **`-t`**\
  Check the configuration and the host keys, then exit. The status is 0 when both are usable.

- **`-V`**, **`--version`**\
  Display the program version.

- **`--help`**\
  Display usage information.

The options `-d`, `-i`, and `-u` of OpenSSH are refused.

### Options for tests

Breenix's sshd takes two more options, which its own tests use. Other systems refuse them.

- **`--allow-peer ADDRESS`**\
  Stay in the foreground, close every connection that is not from this IPv4 address, and end after 45 seconds. Logins need a key as always.

- **`--lease-done FILE`**\
  With `--allow-peer`, end as soon as FILE exists. It is an absolute path.

## Limits

What the client sent through a forwarded connection goes on to the program here after the client has closed it. A program that then takes none of it for 10 minutes loses the rest. The original waits without an end.

The ssh of OpenSSH hides the rhythm of your typing with a server that offers a message for it, and this one offers none. Wonderland's ssh hides it with every server.

## Configuration

[sshd\_config(5)](sshd_config.5.md) describes the file. sshd reads all that OpenSSH's sshd does. It warns about a line that asks for a comfort that it lacks, such as X11Forwarding, and goes on. It does not start with a line that restricts or protects something in a way that it cannot, such as HostKeyAlgorithms with only keys of security devices. The page lists the lines of both kinds.

## Exit status

0 when `-t`, `-T`, or `-G` finds what it checks usable, or when a detaching server's listeners are ready; 1 for an option or host key error; 255 for an error in the configuration, also at SIGHUP, or when sshd can listen nowhere. A server that runs with `-D` ends with 0 at SIGTERM, and with 255 at SIGQUIT.

## Files

`/etc/ssh/sshd_config`, `/etc/ssh/ssh_host_ed25519_key`, `/etc/ssh/ssh_host_ecdsa_key`, `/etc/ssh/ssh_host_rsa_key`, `~/.ssh/authorized_keys`, `/etc/nologin`, `/etc/shells`, `/etc/environment`, `/etc/default/locale`, `/var/log/auth.log`

- **`/etc/security/limits.conf`**, **`/etc/security/limits.d/*.conf`**\
  The limits of each connection, also of one that only forwards ports, and how many sessions the user can have. A client with too many reads so on its standard output, and the session ends with the status 254. So does one whose priority or root directory cannot be set. Neither can forward anything, and sshd says in its log why. With another root directory from there, ChrootDirectory is a path in it, and so are those of forwarded Unix sockets and of the socket of the client's agent. SFTP starts there only if nobody but root can change that directory. Only a server that runs as root reads the files. See [limits.conf(5)](limits.conf.5.md).

## Related

[ssh(1)](ssh.md), [ssh-keygen(1)](ssh-keygen.md), [login(1)](login.md), [sftp(1)](sftp.md), [sshd\_config(5)](sshd_config.5.md), [limits.conf(5)](limits.conf.5.md), [sftp-server(8)](sftp-server.md), utmp(5)

[Manual page](../../userland/man/pages/man8/sshd.8) · [All commands](README.md)
