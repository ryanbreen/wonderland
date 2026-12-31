<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sshd.8. Do not edit it by hand. -->

# sshd

Serve SSH logins, commands, file transfers, and forwarding.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in 44 of its [45 test cases](../../userland/sshd/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only checks its settings · FreeBSD: yes · Breenix: yes

> [!NOTE]
> **What's missing:** Tunnels work on Linux and Breenix only. `sshd` warns about a setting that it cannot carry out, or refuses to start with it. On FreeBSD the rules in `/etc/pam.d/sshd` hold too, but that part has only been built for it and tested elsewhere. Take care when you put it in the place of a server that took keys only: without `PasswordAuthentication no` in its configuration, and `KbdInteractiveAuthentication no` too if that has `UsePAM yes`, it takes passwords, as OpenSSH's does. [Limits](#limits) has more.

> [!WARNING]
> This server has had no outside audit. Do not rely on it to protect secrets, and do not put it in place of the system's own.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Configuration](#configuration) · [Exit status](#exit-status) · [Files](#files) · [Where it works](#where-it-works) · [Limits](#limits) · [Related](#related)

## Examples

See on another port why a login fails, while the server of the system goes on:

sshd `-ddd` `-p` 2222

See what counts for one user from one address:

sshd `-T` `-C` `user=ann,addr=192.0.2.7`

Run a server of your own on port 2222, for yourself alone:

```sh
ssh-keygen -t ed25519 -N "" -f ~/host_key
sshd -D -e -p 2222 -h ~/host_key -o PidFile=none
```

Let the group staff in with a key and then a password, and everyone else with a key only, in `/etc/ssh/sshd_config`:

```
PasswordAuthentication no
KbdInteractiveAuthentication no
Match Group staff
    PasswordAuthentication yes
    AuthenticationMethods publickey,password
```

## Usage

```
sshd [-46DdeGiqTtV] [-C CONNECTION] ... [-c CERTIFICATE] ... [-E LOG] [-f CONFIG]
     [-g TIME] [-h HOST_KEY] ... [-o LINE] ... [-p PORT] ... [-u COLUMNS]
```

sshd accepts SSH version 2 connections. As the account that logged in, it runs shells, commands, and the sftp subsystem, and it forwards connections. A connection can have many sessions at once, as with ControlMaster of OpenSSH's ssh. It reads its settings from `/etc/ssh/sshd_config`, or from the file named with `-f`, and then the options on its command line, which win.

A login takes a public key, a certificate, a password, or a ticket of Kerberos, and AuthenticationMethods can ask for several of them, one after the other. With a key, the client must prove that it holds an Ed25519, ECDSA, or RSA key listed in the account's `~/.ssh/authorized_keys`, in the files that AuthorizedKeysFile names, or by AuthorizedKeysCommand, or one with a certificate of an authority that these lines or TrustedUserCAKeys name. A key can be in a security key. root logs in with a key and not with a password, unless PermitRootLogin says something else.

The client can send a password, or with UsePAM yes be asked for it by the method keyboard-interactive, and sshd holds it against the hash in shadow(5), as [login(1)](login.md) does. A wrong password takes `FAIL_DELAY` seconds, as login.defs(5) says, and at least half a second. The answer is the same, and takes as long, when there is no such user, when the user may not log in, or when the account is locked or has no password. An account without a password is open only with PermitEmptyPasswords yes. An account whose password is locked still logs in with a key.

Nobody logs in to an expired account, or to one whose password has been too old for longer than shadow(5) allows. When a password has only become too old, keyboard-interactive asks for a new one. After the methods password and publickey, the session changes the password with [passwd(1)](passwd.md) and ends: it needs a terminal for that, and forwards nothing.

The shell of the account must be a program, or nobody logs in to it. `/etc/shells` does not matter. While `/etc/nologin` exists, only root logs in, and the clients of others show its text. sshd asks nobody about their passwords then, so a right one and a wrong one get the same answer after the same time, and the connection ends.

`To take no passwords,` as before a machine is open to the Internet, write PasswordAuthentication no in the configuration, and KbdInteractiveAuthentication no if it has UsePAM yes. Without a configuration, passwords count.

### With the rules of PAM

With UsePAM yes, on a system that has rules, those in `/etc/pam.d/sshd` count too. [Where it works](#where-it-works) says what is different on FreeBSD. See [pam.d(5)](pam.d.5.md). PAMServiceName names the file of another service. The modules check a password in place of what the text above says, and with keyboard-interactive they ask their own questions, such as for a new password. They say whether the account may be used, also when a key logged in. They open a session, as root and before anything runs for the user, and it is closed after the last channel, also when the client goes away. The groups, the limits, the umask, and the variables that they set are those of the session.

sshd's own checks stay. A user whom it refuses does not get in, whatever the modules say, so `/etc/nologin`, a shell that is no program, an expired account, and DenyUsers hold as before. The modules are asked all the same, and get a password that is nobody's, so that the client cannot tell why.

If the file of rules is damaged, or asks for a module that is not here, nobody logs in, with a key either. So keep a session open while you change it. [pam.d(5)](pam.d.5.md) names the ways back. Without UsePAM yes, and on a system without rules, no module is asked.

### Kerberos

With GSSAPIAuthentication yes, a user can log in with a ticket of Kerberos, and with GSSAPIKeyExchange yes the ticket also proves to the client who the server is. The machine needs a keytab with the key of host/NAME, which is `/etc/krb5.keytab` or what `default_keytab_name` in krb5.conf says. Only root may own it, and nobody but root and its group may be able to read it. A keytab that is open to others is not used.

Somebody from the realm of this machine, which `default_realm` names, may log in as the user with the same name. With a file `~/.k5login`, only the names in it may, one on each line, and it has to belong to the user or root, and to be writable by nobody else. In krb5.conf, `auth_to_local`, `auth_to_local_names`, `k5login_directory`, and `k5login_authoritative` change that. A line of `.k5login` needs the realm too, as in `una@EXAMPLE.COM`, and a line that is no such name lets nobody in. Names are compared byte for byte. One with control characters, or with bytes that are not UTF-8, is nobody's here unless `.k5login` lists it, and the log shows it with escapes such as \\x07.

A ticket only says who somebody is. All else holds as for a key: AllowUsers and its kin, PermitRootLogin, the shell, an account that has expired, `/etc/nologin`, the rules of PAM for accounts and sessions, and MaxAuthTries. Without PAM, a user whose password is locked does not get in with a ticket either.

Tickets that the user gives along go into a file of the user in `/tmp`, which KRB5CCNAME names in the session. It goes when the connection ends, also when a signal ends sshd's process for the connection. Only SIGKILL and a crash of the machine leave the file. But sshd takes away no file except its own: when a program puts a new one in its place, as MIT's kinit(1) does, also with `-R`, that one stays, unless the user runs kdestroy(1). A file that stays holds the tickets, readable for the user and root, until someone removes it or `/tmp` is emptied. The tickets in it end at their own time.

With KerberosAuthentication yes, sshd asks the realm whether a password is right, and proves the answer with a key of the machine. Any host/NAME in the keytab will do, and the newest key is tried first. Other names in the keytab, such as HTTP/NAME, do not count for this. To refuse a password takes as long for every user and every reason: `FAIL_DELAY` of login.defs(5), or a multiple of it when the realm is slow. A module of PAM can ask for more. The log says why there are no logins with Kerberos, with a line for each connection that tries one.

sshd keeps no list of tickets that it has seen. It needs none: whoever repeats the ticket of somebody else cannot sign the connection with the key in it.

### Sessions

A command request runs as the account's shell with `-c` and the client's command string, byte for byte; a command containing a NUL byte is refused with status 1. A program begins with the usual action for every signal, and with none held back.

A session ends when its program has ended and all of its output is sent, and the client gets the exit status or the name of the signal before that, also when the output ended first. When the client closes the session earlier, as one that shares its connection does, the program goes on without a reader for its output, or gets a hangup if it has a terminal, and the client still gets its status. When the connection is gone, sshd waits for no program. The client has to close each channel too: with 4096 that sshd has closed and the client has not, it gets no new ones.

A session with a terminal gets a pseudoterminal owned by the account, and it is recorded in utmp, wtmp, and lastlog while it runs. Each wrong password is recorded in btmp, and so is a connection that ends without a key the account authorizes. Each login has a line in `/var/log/auth.log`, and so has each wrong password, with the user and the reason, such as a hash that sshd cannot check. If that file cannot be written, [syslogd(8)](syslogd.md) gets the line.

The log goes to [syslogd(8)](syslogd.md), with the facility of SyslogFacility. On Breenix, a server that runs with `-D` writes it to standard error, which the system keeps. It has each login, and for each one that fails the user, the address, and the reason. A client that leaves before it is logged in is there too, with the user if it named one. The lines that other programs look for are those of OpenSSH: Accepted, Failed, and Invalid user. The log never has a password. As in OpenSSH, its errors are what goes wrong in the server, and a client that reaches MaxAuthTries. What else a client does, and the start and the end of the server, have the level INFO. Without a syslogd, a server with `-D` writes to standard error, and one that detaches only says there what keeps it from starting.

A connection has two minutes to log in, or the time that LoginGraceTime gives. MaxStartups limits how many connections may be waiting to. An address whose logins fail again and again is refused for a while, as PerSourcePenalties says.

Without `-D`, sshd binds its listeners, prepares its host key, and then detaches into a new session, so the command returns once they are ready. An address that it cannot listen on is reported, and sshd goes on with the others, if there are any. The detached server works in / with `/dev/null` for its standard input, output, and error. A service manager that supervises the server runs it with `-D`.

The file of PidFile has the process ID of the server while it runs. SIGTERM and SIGQUIT end the server, and it takes the file away. Connections that are open then go on.

At SIGHUP sshd starts itself again, with the same arguments and process ID, and so it reads its configuration again and takes a new program that was installed in its place. Connections that are open go on with the old configuration, and those that have not logged in yet still count for MaxStartups and PerSourceMaxStartups. The penalties of PerSourcePenalties are forgotten. For a moment nobody can connect. sshd writes PidFile again. With a mistake in the configuration the server ends, says why in its log, and leaves no PidFile, as OpenSSH's does, so check the file with `-t` first. When the program, or without `-D` the folder in which sshd was started, is no longer there under its name, the server says so in its log, and goes on with its old settings. Names of files in the arguments that do not begin with / still work after SIGHUP. OpenSSH's sshd ends with such a name, unless `-D` keeps it in its folder.

Serving connections needs Linux, FreeBSD, or Breenix. On macOS sshd reads its options, configuration, and host keys, and only `-t`, `-T`, and `-G` are useful. [Where it works](#where-it-works) says what is different on FreeBSD.

A server for everyone needs root. One that another account runs lets in that account and no other, and only with a key, because it cannot read shadow(5). It needs a host key of its own, a port from 1024 on, and a PidFile that it can write, or none. When the account has expired or its password is too old, it does not know that and lets it in, as OpenSSH's does. It records nothing in utmp(5), and has no ChrootDirectory.

The server names itself `OpenSSH_compatible_Wonderland` to its clients. Some clients use a part of the protocol only with a server whose name begins with OpenSSH: [ssh(1)](ssh.md) then says when nobody reads the output of a command any more, so that ssh HOST yes | head `-1` ends.

A session has `SSH_CLIENT` and `SSH_CONNECTION` in its environment, which name the client's address and port and the server's, and with a terminal `SSH_TTY`. With the client's agent it has `SSH_AUTH_SOCK`, a socket in a directory of the account's own below `/tmp`, which lasts as long as the connection. With the client's display it has DISPLAY, and with ExposeAuthInfo yes `SSH_USER_AUTH`. The variables in `/etc/environment` and `/etc/default/locale`, such as `LANG=en_US.UTF-8`, are in it too, and count for more than those that the client sends. [su(1)](su.md) says how these files are read.

On Linux and Breenix, a server that runs as root makes the folder `/run/user/UID` for the user, which `XDG_RUNTIME_DIR` names, and takes it away after the last session. [login(1)](login.md) says more, also about how much goes in. Below a ChrootDirectory a session has none.

With PermitUserEnvironment, the lines `NAME=VALUE` in `~/.ssh/environment` are in it as well. Blank lines and lines that start with # do not count.

Before a shell or a command starts, also one that a key names, the account's shell has `/bin/sh` run `~/.ssh/rc`, if it is there and PermitUserRC and the options of the key allow it, and `/etc/ssh/sshrc` if not. For a subsystem and ForceCommand only `/etc/ssh/sshrc` runs, and for internal-sftp neither does. With the client's display, the file that runs gets a line with the name and the digits of the cookie on its standard input, and has to give them to xauth(1). When neither runs, sshd does that. This is one way to do it in the file:

```
if read name cookie && [ -n "$DISPLAY" ]; then
    echo "add unix:${DISPLAY#*:} $name $cookie" | xauth -q -
fi
```

### SFTP

The SFTP server is part of sshd, and serves version 3 of the protocol. The words after internal-sftp in [sshd\_config(5)](sshd_config.5.md) are its options, which are those of [sftp-server(8)](sftp-server.md). Of the extensions that [sftp(1)](sftp.md) and [scp(1)](scp.md) of OpenSSH use, it has posix-rename, which replaces a file, statvfs, fstatvfs, hardlink, fsync, lsetstat, limits, expand-path, copy-data, home-directory, and users-groups-by-id. The long name of a file has the form of a line of ls `-l`. A request for a symbolic link has the target first, as with OpenSSH's server, and not the link, as the draft of the protocol has it.

### Forwarding

sshd connects to hosts, ports, and Unix sockets for the client (ssh `-L`, `-D`, and `-W`), listens on ports and Unix sockets for it (ssh `-R`), and leads programs to its agent (ssh `-A`) and to its display (ssh `-X`). It does all of that as the account. [sshd\_config(5)](sshd_config.5.md) and the options of a key say what is allowed. The file of a Unix socket stays when its forwarding ends, as with OpenSSH.

On Linux and Breenix, and only when PermitTunnel in [sshd\_config(5)](sshd_config.5.md) says so, sshd also makes a network device for a tunnel of the client (ssh `-w`), and carries packets between it and that of the client. It makes the device as the account. So that takes root, or a device that root has made for that account before. Programs find the name of the device in `SSH_TUNNEL`.

For a client's display, sshd listens at port 6010, or at the next one that is free, and gives the programs DISPLAY and a cookie in `~/.Xauthority` that is good for this one session. Other users of the machine reach the port too, but have no cookie, and the client turns them away. root can read the cookie. The display is there until the session ends or the client closes it. As with OpenSSH, connections that programs have to it by then stay. With AddressFamily inet or inet6, sshd also takes the port at the addresses of the other family, and does not listen there. A program of another user cannot have it then, and so gets no cookie from a program that tries that address first. With OpenSSH's sshd it can.

### authorized\_keys

The file, its folder, and those above have to be the user's or root's, and nobody else may write to them. A group may write to what is the user's when it has the number of the account, and that account alone is in it, as after a umask of 002 where each user has a group. This has to be sure: `/etc/group` and `/etc/passwd` name nobody else, the group has no password, there or in `/etc/gshadow`, with which others could join it by [newgrp(1)](newgrp.md), and `/etc/gshadow` gives it no other member or administrator. Also, nsswitch.conf(5) names no other source that could add somebody, where systemd counts only for an account that it puts in this group, and no access control list, acl(5), gives the file or the folder to more. Otherwise the keys do not count, and the log says why.

A line of the file is the type of a key, the key, and a comment. Options can stand in front, with commas between them:

- **`command="COMMAND"`**\
  Run COMMAND in place of what the client asks for, which is in `SSH_ORIGINAL_COMMAND`. ForceCommand counts for more.

- **`from="LIST"`**\
  Only for clients whose address the list has, or whose name with UseDNS yes.

- **`expiry-time="TIME"`**\
  Only before this time, YYYYMMDD\[Z] or YYYYMMDDHHMM\[SS]\[Z].

- **`no-pty`**, **`no-port-forwarding`**, **`no-agent-forwarding`**, **`no-X11-forwarding`**, **`no-user-rc`**\
  No terminal, no forwarding of ports and Unix sockets, none of the agent, none of the display, or no `~/.ssh/rc`. A key without the forwarding of ports gets no tunnel either, unless it has tunnel.

- **`tunnel="N"`**\
  The number of the only device that a tunnel can have, or any. A client that asks for another one gets none. PermitTunnel has to allow the tunnel all the same.

- **`restrict`**\
  All five of them. pty, port-forwarding, agent-forwarding, X11-forwarding, and user-rc after it allow one again.

- **`environment="NAME=VALUE"`**\
  A variable for the sessions, when PermitUserEnvironment allows its name. It can be there several times, and the first one of a name counts. NAME has letters, digits, and `_` only, or the line logs nobody in.

- **`cert-authority`**\
  The key is one of an authority, and logs in who has a certificate of it. The certificate must have the name of the user, or no names at all.

- **`principals="LIST"`**\
  With cert-authority: the names of which the certificate must have one, in place of the name of the user. A line that has it without cert-authority logs nobody in.

- **`permitopen="HOST:PORT"`**, **`permitlisten="[HOST:]PORT"`**\
  The only places that a forwarding may lead to, or listen on. Each can be there several times. They count beside PermitOpen and PermitListen. A key with permitopen connects to no Unix socket, and one with permitlisten listens on none. OpenSSH does the same for permitopen only.

- **`no-touch-required`**, **`verify-required`**\
  For a key in a security key: take a signature for which nobody touched the device, or only one for which the user gave the PIN. Without them, somebody has to touch it. What a certificate says counts too: both the line and the certificate must do without the touch, and either can ask for the PIN. PubkeyAuthOptions can ask for more of all keys.

A line with an unknown option is left out. What a certificate limits counts beside the options of its line, and `~/.ssh/rc` runs only when it has permit-user-rc. When both name a command, it must be the same, or nobody logs in.

## Options

- **`-4`**, **`-6`**\
  Use IPv4 or IPv6 addresses only, whatever AddressFamily says.

- **`-C CONNECTION`**\
  With `-T`, print the configuration for a connection: parts with commas between them, of `user=NAME`, `host=NAME`, `addr=ADDRESS`, `laddr=ADDRESS`, `lport=PORT`, `rdomain=NAME`, and invalid-user. It can be repeated. Match lines that ask for LocalPort need lport.

- **`-c CERTIFICATE`**\
  Show clients this certificate of a host key, as a HostCertificate line does. It can be repeated, once for each host key.

- **`-D`**\
  Stay in the foreground instead of detaching.

- **`-d`**\
  Serve one connection in the foreground without another process, write the log to standard error, with what sshd does at each step, and end with the status 255. The client's session shows its environment. `-dd` and `-ddd` write more, such as what both sides offer and the number of each packet. LoginGraceTime does not count, and there is no PidFile. The lines are like those of OpenSSH where both do the same, but not all the same.

- **`-E LOG`**\
  Add the log to the end of the file LOG, which only its owner can read if it is new. What is wrong with an option, and a CONFIG that cannot be opened, still go to standard error.

- **`-e`**\
  Write the log to standard error and not to [syslogd(8)](syslogd.md).

- **`-f CONFIG`**\
  Read CONFIG instead of `/etc/ssh/sshd_config`. A missing CONFIG is an error. A missing default file leaves every setting at its default.

- **`-G`**\
  Print the configuration as `-T` does, without a look at the host keys.

- **`-g TIME`**\
  How long a connection may take to log in, in place of LoginGraceTime.

- **`-h HOST_KEY`**\
  Read a host key from `HOST_KEY`, an Ed25519, ECDSA, or RSA key without a password, in the format of OpenSSH or in PEM. To serve with it, the file must be a regular file, not a symbolic link, owned by root or the account sshd runs as, and no other user may read or write it; its directory must be owned by one of those two and writable by no one else. `-t` checks only that the caller's own key is not readable by others. `-h` can be repeated. Its keys count before those of the HostKey lines of the configuration. Of several keys of one type, clients see the first. sshd names the others in its log.

- **`-i`**\
  Serve the one connection that is on standard input and output, as [inetd(8)](inetd.md) starts a server, and end with it. The host keys are read each time. A connection that is not one of TCP has the address UNKNOWN.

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

- **`-u COLUMNS`**\
  With UseDNS yes, record the name of a client in utmp(5) only when it is no longer than this, and its address otherwise. The default, 65, is also the most: with a larger number, as with 0, there are only addresses, and only a pattern makes sshd look up a name.

- **`--only-port=PORT`**\
  Listen on this port alone. It takes the place of `-p`, of the Port lines, and of the port in a ListenAddress line, whose address stays. So a second server can use the configuration of the first one.

- **`-V`**, **`--version`**\
  Display the program version.

- **`--help`**\
  Display usage information.

### Options for tests

Breenix's sshd takes two more options, which its own tests use. Other systems refuse them.

- **`--allow-peer ADDRESS`**\
  Stay in the foreground, close every connection that is not from this IPv4 address, and end after 45 seconds. Logins need a key as always.

- **`--lease-done FILE`**\
  With `--allow-peer`, end as soon as FILE exists. It is an absolute path.

## Configuration

[sshd\_config(5)](sshd_config.5.md) describes the file. sshd reads all that OpenSSH's sshd does. It warns about a line that asks for a comfort that it lacks, such as IPQoS, and goes on. It does not start with a line that restricts or protects something in a way that it cannot, such as HostKeyAlgorithms without any algorithm that it has. The page lists the lines of both kinds.

## Exit status

0 when `-t`, `-T`, or `-G` finds what it checks usable, or when a detaching server's listeners are ready; 1 for an option or host key error; 255 for an error in the configuration, also at SIGHUP, when sshd can listen nowhere, or at the end of the connection of `-d`. With `-i`, 255 when nobody logged in, and 0 otherwise. A server that runs with `-D` ends with 0 at SIGTERM, and with 255 at SIGQUIT.

## Files

`/etc/ssh/sshd_config`, `/etc/ssh/ssh_host_ed25519_key`, `/etc/ssh/ssh_host_ecdsa_key`, `/etc/ssh/ssh_host_rsa_key`, `~/.ssh/authorized_keys`, `~/.ssh/environment`, `~/.ssh/rc`, `/etc/ssh/sshrc`, `/etc/passwd`, `/etc/shadow`, `/etc/login.defs`, `/etc/nologin`, `/etc/environment`, `/etc/default/locale`, `/var/log/auth.log`

- **`/etc/pam.d/sshd`**\
  The rules, with UsePAM yes. See [pam.d(5)](pam.d.5.md).

- **`/etc/krb5.conf`**, **`/etc/krb5.keytab`**, **`~/.k5login`**\
  The settings of Kerberos, the key of this machine, and who may log in as the user.

- **`/etc/security/limits.conf`**, **`/etc/security/limits.d/*.conf`**\
  The limits of each connection, also of one that only forwards ports, and how many sessions the user can have. A client with too many reads so on its standard output, and the session ends with the status 254. So does one whose priority or root directory cannot be set. Neither can forward anything, and sshd says in its log why. With another root directory from there, ChrootDirectory is a path in it, and so are those of forwarded Unix sockets and of the socket of the client's agent. SFTP starts there only if nobody but root can change that directory. Only a server that runs as root reads the files, and with the rules of PAM only `pam_limits` does. See [limits.conf(5)](limits.conf.5.md).

## Where it works

On FreeBSD sshd takes keys and passwords, and it checks accounts and passwords in `/etc/master.passwd`, as [login(1)](login.md) says under [Where it works](#where-it-works). An account that pw(8) has locked, or whose time is over, is refused, with a key too. The class of the user in login.conf(5) sets the limits, the priority, the umask, and the environment, and says when and from where a user can log in. Sessions are recorded in utmpx(5).

`PAM decides there` with UsePAM yes, and without a UsePAM line, as at the system's own sshd. The rules are those of FreeBSD's pam.conf(5): the first of `/etc/pam.d/sshd`, `/etc/pam.conf`, `/usr/local/etc/pam.d/sshd`, and `/usr/local/etc/pam.conf` that has some, or else those of other. These modules are here, in sshd itself: `pam_deny`, `pam_google_authenticator`, `pam_group`, `pam_lastlog`, `pam_login_access`, `pam_nologin`, `pam_oath`, `pam_permit`, `pam_rootok`, `pam_self`, and `pam_unix` without NIS. A rule that requires another one, such as `pam_radius` or `pam_krb5`, lets nobody in, and neither do rules with a mistake. The log says which rule it was. The modules only say who gets in. The limits, the umask, and the variables of a session come from the login class.

`This part has not run on FreeBSD yet.` It was built for it, and tests of the rules pass elsewhere. So try it beside the system's sshd first, and keep a session open.

With UsePAM no, no rule of `/etc/pam.d` and `/etc/login.access` holds, and only PasswordAuthentication yes lets users in with a password. The system's sshd reads the same `/etc/ssh/sshd_config` and would stop asking PAM too, so while it runs, leave that file alone and give this server `-o UsePAM=no`.

The other defaults are those of the system's sshd: PasswordAuthentication and PermitRootLogin are no, XAuthLocation is `/usr/local/bin/xauth`, and PidFile is `/var/run/sshd.pid`.

The file sshd/rc.d/wonderland\_sshd of Wonderland's sources starts it with rc(8), beside the system's own sshd, on the port 2222, also if a ListenAddress line in the configuration has a port. Put it into `/usr/local/etc/rc.d`, and set `wonderland_sshd_enable` to YES with sysrc(8). The lines at its top say which other settings there are. `"service wonderland_sshd configtest"` says whether sshd can start. A restart asks the same before it stops the server that runs.

## Limits

The modules of [pam.d(5)](pam.d.5.md) are those of [pam\_modules(8)](pam_modules.md), and no others. Without them sshd has no other way to check a password than shadow(5). It checks hashes of SHA512 (`$6$`), SHA256, bcrypt, scrypt, MD5, DES, and NT. For the yescrypt (`$y$`) that Debian's passwd writes, it needs another program, `/usr/libexec/yescrypt-hash`. With any other hash, the login is refused and the log says why. [passwd(5)](passwd.5.md) says more.

The answer to a wrong password waits for `FAIL_DELAY`, or for the check of the password if that takes longer. Then, as on a slow machine with a short `FAIL_DELAY` and a very long password, the time can tell that there is an account with an old and fast kind of hash.

The checks of an account are the same with and without UsePAM. OpenSSH's sshd without it lets a key in to an account whose password is too old. This one refuses the login when the password has been too old for longer than shadow(5) allows, and otherwise has the session change the password first. When an account has expired, or `/etc/nologin` keeps it out, the connection ends, in the case of `/etc/nologin` after the wait for a wrong password if one came. OpenSSH's with PAM does that too after a key or the method password, but keyboard-interactive asks again there. The same goes for an account that a module refuses.

With UsePAM yes, a client has as many tries with keyboard-interactive as MaxAuthTries and the modules leave it. When a module says that there were too many, no method takes a password any more. Where [limits.conf(5)](limits.conf.5.md) names another root directory for a user, the SFTP server inside sshd does not start with these rules, but [sftp-server(8)](sftp-server.md) does.

A client that sends a new password together with the old one is refused. OpenSSH's sends one only when a server asks for it, and neither this server nor OpenSSH's does.

There is no login by host, and the key of the server cannot be in a security key. Tunnels are for Linux and Breenix alone. Of Kerberos, only the kinds of encryption with AES work, and the tickets of a session go into files.

A user with a root directory, by ChrootDirectory or [limits.conf(5)](limits.conf.5.md), gets no tunnel, and neither does one for whom DisableForwarding is yes. PermitTunnel in a Match block and `tunnel="N"` are about the others.

OpenSSH's sshd runs `/etc/ssh/sshrc` for its internal SFTP server too. This one does not: what the file prints would break the transfer.

What the client sent through a forwarded connection goes on to the program here after the client has closed it. A program that then takes none of it for 10 minutes loses the rest. The original waits without an end.

The ssh of OpenSSH hides the rhythm of your typing with a server that offers a message for it, and this one offers none. Wonderland's ssh hides it with every server.

sshd does not tell clients which other host keys it has. So UpdateHostKeys of [ssh\_config(5)](ssh_config.5.md) learns none from it, and before you take an old host key away, users need the new one in their `known_hosts` by another way, such as [ssh-keyscan(1)](ssh-keyscan.md).

## Related

[ssh(1)](ssh.md), [ssh-keygen(1)](ssh-keygen.md), [login(1)](login.md), [passwd(1)](passwd.md), [sftp(1)](sftp.md), [sshd\_config(5)](sshd_config.5.md), [limits.conf(5)](limits.conf.5.md), shadow(5), [sftp-server(8)](sftp-server.md), [syslogd(8)](syslogd.md), utmp(5), xauth(1)

[Manual page](../../userland/man/pages/man8/sshd.8) · [All commands](README.md)
