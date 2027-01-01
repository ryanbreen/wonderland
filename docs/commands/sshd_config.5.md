<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/sshd_config.5. Do not edit it by hand. -->

# sshd\_config

Settings of the SSH server.

[Where it works](#where-it-works) says how the systems differ.

**On this page:** [Examples](#examples) · [Description](#description) · [Settings that sshd carries out](#settings-that-sshd-carries-out) · [Lines that get a warning](#lines-that-get-a-warning) · [Lines that stop the start](#lines-that-stop-the-start) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

## Examples

Keys only, and no login of root:

```
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin no
```

Passwords only from the network at home, and a key and a password from elsewhere:

```
AuthenticationMethods publickey,password publickey,keyboard-interactive
Match Address 192.168.1.0/24
    AuthenticationMethods any
```

## Description

sshd reads `/etc/ssh/sshd_config`, or the file that `-f` names, after the lines that `-o` gives. Each line has a keyword and its arguments. The case of a keyword does not matter, and one = may stand between the two. Blank lines and lines that start with # are left out, and so is the rest of a line after a word that starts with #. Quotes keep the spaces of an argument together, and a backslash keeps a quote, a space, or a backslash.

When a keyword is there more than once, its first line counts. Every line of Port, ListenAddress, HostKey, HostCertificate, AcceptEnv, AllowUsers, DenyUsers, AllowGroups, and DenyGroups counts, the first Subsystem line of each name, the first value of each name of PerSourcePenalties, and the last line of MaxStartups. The lines of a Match block count in place of those outside. A keyword that may not be in a block for some connections is a setting of the whole server, and its lines after Match all count like the lines before.

sshd knows every keyword that OpenSSH 10.0 has, and reads their values as it does. This page says what each one does here:

- the settings that sshd carries out
- the lines that ask for a comfort that sshd lacks. It warns that the option is unsupported and why, leaves the line out, and goes on.
- the lines that restrict or protect something in a way that sshd cannot. It says which line it is and why, and does not start.

A line that never counts, because of an earlier line, `-o`, or a line after Match all, gets no warning and does not stop the start. Its value must still be valid.

sshd `-T` prints what the server does, and so shows the effect of a file. Of a list of algorithms, it prints those that sshd has.

### Patterns

A list has entries with commas between them. In an entry, \* stands for any text and ? for one character. An entry that starts with ! turns around: a list does not hold for what such an entry matches, whatever else is in it. An address can also match a network, such as 10.0.0.0/8. The bits of the address after the prefix must be 0. An address in full can have any of its forms: 2001:0DB8:0:0::1 is 2001:db8::1. With \* or ?, an entry has to match the shortest one, in which sshd writes addresses.

A client is known by its address, and a pattern with a name never matches it, unless UseDNS is yes.

### Tokens

In AuthorizedKeysFile, AuthorizedPrincipalsFile, and ChrootDirectory, %h is the home directory, %u the name, and %U the user ID of the account, and %% is a percent sign. A path with another token names nothing.

AuthorizedKeysCommand and AuthorizedPrincipalsCommand, and the users that run them, have these too, and %C for the address and port of the server and then those of the client, %D for nothing, because there are no routing domains, %f for the fingerprint of the key, %k for the key or certificate in base64, and %t for its type. AuthorizedPrincipalsCommand also has %F, %K, and %T for the same three of the authority, %i for the name of the certificate, and %s for its serial number. A command with another token does not run.

## Settings that sshd carries out

Those with an asterisk may be in a Match block.

- **`AcceptEnv PATTERN ... *`**\
  The variables that a client may set for its sessions, with \* and ? in their names (default none). Those that sshd sets itself, such as HOME and PATH, stay as they are. The server's own SFTP server gets none of them. Allow no name that changes how programs start, such as `LD_PRELOAD`, where ForceCommand or the options of a key limit what a user can run.

- **`AddressFamily any|inet|inet6`**\
  Use all addresses, IPv4 ones only, or IPv6 ones only (default any), to listen, and for forwardings.

- **`AllowAgentForwarding yes|no *`**\
  Whether programs may use the client's agent (default yes).

- **`AllowTcpForwarding yes|no|local|remote *`**\
  Whether sshd forwards ports: local allows the connections that it makes for the client, and remote those that it accepts (default yes).

- **`AllowStreamLocalForwarding yes|no|local|remote *`**\
  The same for Unix sockets. As in OpenSSH, AllowTcpForwarding must allow the direction too, and a list of PermitOpen leaves Unix sockets out.

- **`AllowUsers`**, **`DenyUsers USER[@ADDRESS] ... *`**\
  Let only these users in, or keep these out. USER and ADDRESS are lists.

- **`AllowGroups`**, **`DenyGroups GROUP ... *`**\
  The same for the groups of a user. sshd looks at DenyUsers, AllowUsers, DenyGroups, and AllowGroups, in this order.

- **`AuthenticationMethods LIST ... | any *`**\
  What a login takes (default any, which is any one method). A LIST has methods with commas between them, and the client must do all of one LIST, in its order. The methods are publickey, password, keyboard-interactive, gssapi-with-mic, gssapi-keyex, and none. publickey,publickey asks for two different keys. Certificates count as publickey, and options of all the keys hold. keyboard-interactive:pam is the same as keyboard-interactive, and with another word after the colon nobody gets past the step. A LIST with a method that is turned off is named in the log and left out, and with no LIST left sshd does not start.

- **`AuthorizedKeysCommand COMMAND *`**, **`AuthorizedKeysCommandUser USER *`**\
  A program that prints lines like those of an `authorized_keys` file, and the user who runs it (defaults none). sshd runs it for each key that a client offers and that neither the files of AuthorizedKeysFile nor TrustedUserCAKeys let in, and passes the name of the user when COMMAND has no arguments. The path of the program must be absolute, belong to root, and be writable by no one else. It runs without a shell, in /, with USER, LOGNAME, HOME, and PATH as its whole environment, and with its standard error in the log. When it ends with a status that is not 0, what it printed does not count. It ends with the time to log in. The command without a line for its user stops the start. In a Match block it does not, as in OpenSSH: then the command does not run, and the log of each login that needs it says so.

- **`AuthorizedKeysFile FILE ... *`**\
  Where the keys of an account are (default `.ssh/authorized_keys` and `.ssh/authorized_keys2`). A path that is not absolute starts at the home directory, and wildcards name several files. none names no file. Each part of the path must belong to root or the account, be writable by no one else, and be no symbolic link. [sshd(8)](sshd.md) describes the lines of a file.

- **`AuthorizedPrincipalsCommand COMMAND *`**, **`AuthorizedPrincipalsCommandUser USER *`**\
  A program that prints lines like those of AuthorizedPrincipalsFile, and the user who runs it (defaults none). It runs as AuthorizedKeysCommand does, after the file, but gets no name of a user by itself.

- **`AuthorizedPrincipalsFile FILE *`**\
  The names that a certificate of TrustedUserCAKeys may have to log in to the account, one on each line (default none). Options of `authorized_keys` can stand in front of a name. As in OpenSSH, the first # of a line begins a comment, even in quotes. The first line whose name the certificate has counts, and the file must be as safe as one of AuthorizedKeysFile. A certificate without names never fits. Without this file and the command, the certificate has to name the user.

- **`Banner FILE *`**\
  Show this text before the login (default none).

- **`CASignatureAlgorithms LIST *`**\
  The signatures of the authorities that sshd takes, written like PubkeyAcceptedAlgorithms: ssh-ed25519, ecdsa-sha2-nistp256, ecdsa-sha2-nistp384, ecdsa-sha2-nistp521, rsa-sha2-512, and rsa-sha2-256, and ssh-rsa when LIST names it.

- **`ChannelTimeout TYPE=TIME ... *`**\
  Close a channel of this type when nothing came or went for this long (default none). TYPE can have \* and ?. The types are session:shell, session:command, session:subsystem:NAME, direct-tcpip, `direct-streamlocal@openssh.com`, forwarded-tcpip, `forwarded-streamlocal@openssh.com`, agent-connection, x11-connection, and tun-connection. As in OpenSSH, session alone counts only before a program runs. global closes all channels once all of them have been silent for this long. The program of a session that is closed so goes on without a reader, or gets a hangup if it has a terminal, and the client gets no status.

- **`ChrootDirectory DIRECTORY *`**\
  Make DIRECTORY the root directory of the sessions (default none). Each part of the path must belong to root and be writable by no one else, or the session does not start. A shell or command must be there with what it needs. internal-sftp needs nothing there. The paths of forwarded Unix sockets, and the socket of the client's agent, are in DIRECTORY too. The server must run as root.

- **`ClientAliveInterval TIME *`**, **`ClientAliveCountMax N *`**\
  Ask a client that has been silent for this long for an answer, and end the connection after N questions without one (defaults 0, for no questions, and 3). With a count of 0 the connection does not end. While keys are renewed there are no questions, and a client from which nothing comes for the same time in all is cut off.

- **`Compression yes|no`**\
  Whether a client may compress the connection (default yes).

- **`DisableForwarding yes|no *`**\
  With yes, sshd forwards nothing, whatever the other lines say.

- **`ExposeAuthInfo yes|no *`**\
  With yes, a session has in `SSH_USER_AUTH` the name of a file that says how its user logged in, with a line for each step (default no): publickey with the type and the key or certificate, password, or keyboard-interactive/pam. Only the user can read the file, and it goes away with the session, or, after ChannelTimeout, with its program.

- **`ForceCommand COMMAND *`**\
  Run COMMAND in place of what the client asks for (default none). Its shell gets the client's command in `SSH_ORIGINAL_COMMAND`. internal-sftp allows SFTP and nothing else, with the options of [sftp-server(8)](sftp-server.md) that follow it.

- **`GatewayPorts yes|no|clientspecified *`**\
  Where a forwarded port listens: on the loopback addresses (no, the default), on all addresses (yes), or on the address that the client names.

- **`GSSAPIAuthentication yes|no *`**\
  Let users log in with a ticket of Kerberos (default no). See KERBEROS in [sshd(8)](sshd.md).

- **`GSSAPICleanupCredentials yes|no`**\
  Take away the tickets that a user gave to the session when the connection ends (default yes). KERBEROS in [sshd(8)](sshd.md) says when they stay all the same.

- **`GSSAPIKexAlgorithms LIST`**\
  The exchanges with a ticket (default gss-group14-sha256-, gss-group16-sha512-, gss-nistp256-sha256-, gss-curve25519-sha256-, gss-group14-sha1-, and gss-gex-sha1-). There is also gss-group1-sha1-, which is weak.

- **`GSSAPIKeyExchange yes|no`**\
  Let a ticket prove who the server is, in the place of its host key (default no).

- **`GSSAPIStoreCredentialsOnRekey yes|no`**\
  When a client that gave tickets comes with newer ones, put them in the place of the old (default no). The client needs GSSAPIRenewalForcesRekey.

- **`GSSAPIStrictAcceptorCheck yes|no`**\
  Take only tickets for host/NAME with the name of this machine (default yes). With no, each key in the keytab counts, which a machine with several names needs. For a password, each host/NAME in the keytab counts with both.

- **`HostCertificate FILE`**\
  A certificate of a host key, for clients that know its authority (default none). There can be one for each key. A file that is missing, is not a certificate, or belongs to none of the host keys is named in the log and left out. sshd shows a certificate whatever its names, times, and type are, and leaves the judgment to the client.

- **`HostKeyAgent PATH|SSH_AUTH_SOCK`**\
  The socket of an [ssh-agent(1)](ssh-agent.md) that holds the private host keys (default none). `SSH_AUTH_SOCK` takes the path from this variable of the server. A path that is not absolute begins in the folder where sshd starts. OpenSSH's looks for it below / once it has left the foreground. The absolute path must fit the address of a socket, about 100 bytes. When it does not, or no agent answers there, sshd says so at the start, and has only the keys that it can read itself. A HostKey file can be a public key, which others may read, or a private one with a passphrase, or be missing: sshd reads the public key from it or from FILE.pub. A private key that sshd can read needs no agent. When the agent does not sign, the connection ends and the log says so.

- **`HostKey FILE`**\
  A host key file, as for `-h` of sshd. With no HostKey line and no `-h`, sshd uses `ssh_host_rsa_key`, `ssh_host_ecdsa_key`, and `ssh_host_ed25519_key` in `/etc/ssh`, those that are there. On Breenix it generates the Ed25519 key from the kernel's random pool on the first start that finds none. Once a client is logged in, sshd tells it all of its keys, so that it can learn a new one before you take an old one away (UpdateHostKeys of [ssh\_config(5)](ssh_config.5.md)).

- **`Include FILE ...`**\
  Read these files here. A path that is not absolute starts at `/etc/ssh`, and wildcards name several files, in the order of their names. A file that is not there is left out. A Match line in FILE ends with it, and in a Match block it adds to the conditions of the block.

- **`IPQoS KIND [KIND] *`**\
  The mark for packets while the client has a session with a terminal, and the one for all others (default ef cs1). One KIND is for both. It is a name such as af21, cs1, or le, a number, or none. The older names lowdelay, throughput, and reliability count as none.

- **`KbdInteractiveAuthentication yes|no *`**\
  Whether clients can use the method keyboard-interactive (default yes). As in OpenSSH, it asks something only with UsePAM yes: for the password, and for a new one when the old one is too old. On a system with rules in [pam.d(5)](pam.d.5.md), their modules ask. Without that, nobody logs in with it, whatever this line says.

- **`KerberosAuthentication yes|no *`**\
  Ask the realm whether a password is right (default no). It has to be on together with PasswordAuthentication. The user is the one of the same name in the realm of this machine.

- **`KerberosOrLocalPasswd yes|no`**\
  When the realm says no, check the password here too (default yes).

- **`KerberosTicketCleanup yes|no`**\
  Take away the tickets of such a login when the connection ends (default yes).

- **`ListenAddress ADDRESS[:PORT]`**\
  An address to listen on, or a name for one or several (default every address). An IPv6 address with a port has brackets, as in \[::1]:22. Without a port of its own, sshd listens there on every port that `-p` or Port gives.

- **`LoginGraceTime TIME`**\
  How long a connection may take to log in (default 2m): seconds, or numbers with s, m, h, d, and w after them, as in 1h30m. 0 sets no limit.

- **`LogLevel LEVEL *`**\
  How much the log has: QUIET, FATAL, ERROR, INFO, VERBOSE, DEBUG, DEBUG2, or DEBUG3 (default INFO). VERBOSE is the same as INFO here. DEBUG1 is DEBUG. `-q` and `-d` count for more.

- **`LogVerbose PATTERN ... *`**\
  Log every message from these places in the source of sshd, whatever LogLevel says, with the place in front. A PATTERN is for FILE::LINE, as in login.rs:\* (default none).

- **`Match CONDITION LIST ...`**\
  The lines up to the next Match line count for connections that meet all conditions, in place of the lines outside. When several blocks do, the first one that has a keyword counts for it. The conditions are User, Group, Host, Address, LocalAddress, LocalPort, and Invalid-User, which has no list. Match all is for every connection.

- **`MaxAuthTries N *`**\
  End a connection once N logins have been refused, with keys and passwords counted together (default 6).

- **`MaxSessions N *`**\
  How many shells, commands, and subsystems a connection may have at a time (default 10). With 0 there are only forwardings. One counts until its program has ended, also when the client or ChannelTimeout closed it before.

- **`MaxStartups START[:RATE:FULL]`**\
  How many connections may be waiting to log in (default 10:30:100). Once START are, sshd turns away RATE percent of the new ones, more as their number grows, and all of them from FULL on. START alone turns away every one from there on.

- **`ModuliFile FILE`**\
  The groups for a key exchange in which the server chooses one, diffie-hellman-group-exchange-sha256 (default `/etc/ssh/moduli`). [ssh-keygen(1)](ssh-keygen.md) makes such a file with `-M`, and says what is in it. When `KexAlgorithms` has that exchange, sshd reads the file when it starts and at SIGHUP, picks one of each size at random, and tests it: a number that is no safe prime is said in the log, and another one is taken. That takes a second at most, before the first client comes in. A client gets the size that it asks for, or the next larger one, and none of less than 2048 bits. Without the file, or a line that fits, sshd takes a group of RFC 7919.

- **`PAMServiceName NAME *`**\
  The service whose rules count with UsePAM yes (default sshd).

- **`PasswordAuthentication yes|no *`**\
  Whether a client can send a password (default yes). [sshd(8)](sshd.md) says how it is checked. no keeps passwords out, but with UsePAM yes, KbdInteractiveAuthentication no is needed too.

- **`PidFile FILE|none`**\
  The file that has the process ID of the server while it runs (default `/run/sshd.pid`). sshd writes to a file that is there only when it belongs to root or to the account of the server, and never by way of a link, which OpenSSH's follows. When the file cannot be written, or another process has it locked, the log says so and sshd goes on without it. Each server on the same machine needs a file of its own. When two have the same one, it names the one that started last, and stays until that one ends. OpenSSH's takes it away when any of them ends.

- **`PerSourceMaxStartups N`**, **`PerSourceNetBlockSize BITS`**\
  How many of them may come from one network of so many address bits (defaults none and 32, for one address).

- **`PerSourcePenalties NAME:VALUE ... | yes | no`**\
  Refuse new connections of an address for a while after others of it went wrong. This is on without a line, as in OpenSSH, and no turns it off. The names with a time are crash (default 90 seconds), when the process of a connection ended by a signal; authfail (5), for a connection with failed logins only; noauth (1), for one that did not try to log in; grace-exceeded (10), for one that LoginGraceTime ended; and refuseconnection (10), for one that RefuseConnection ended. The times of several add up, to no more than max (600). An address is refused once there is more than min (15), and then until all of the time is over. A refused client sees the connection close, and the log names the reason. max-sources4 and max-sources6 (65536) are how many addresses can have penalties at a time. With more, overflow:permissive forgets the penalty that is over first, and overflow:deny-all refuses everyone who is not exempt. overflow6 is the same for IPv6, and follows overflow. PerSourceNetBlockSize makes one address of a network. A wrong password counts for authfail, once for a connection. A user who mistypes nothing but shares an address with one who does waits too: name the networks that are to be spared in PerSourcePenaltyExemptList.

- **`PerSourcePenaltyExemptList LIST`**\
  The addresses and networks that get no penalties (default none).

- **`PermitEmptyPasswords yes|no *`**\
  With yes, an account without a password lets everyone in without a question, when PasswordAuthentication is on, too (default no).

- **`PermitListen [HOST:]PORT ... *`**\
  The ports on which sshd may listen for the client (default any). HOST is a pattern for the address as the client names it, \* stands for every port, and none allows none. A list leaves Unix sockets out, which OpenSSH goes on to allow.

- **`PermitOpen HOST:PORT ... *`**\
  The places that a forwarding may lead to (default any), as the client names them. HOST or PORT can be \*, and none allows none.

- **`PermitRootLogin yes|prohibit-password|forced-commands-only|no *`**\
  How root logs in, which here is every account with the user ID 0: with everything that others can, with a key only (prohibit-password, the default, and its old name without-password), with a key only that has a command in `authorized_keys` or its certificate, or not at all. A refusal looks like that of a wrong password or key.

- **`PermitTunnel yes|point-to-point|ethernet|no *`**\
  Which tunnels a client can have (ssh `-w`, default no): of packets, by a tun device, with point-to-point, of Ethernet frames, by a tap device, with ethernet, or both. sshd makes the device as the user. See Forwarding in [sshd(8)](sshd.md).

- **`PermitTTY yes|no *`**\
  With no, a session gets no terminal.

- **`PermitUserEnvironment yes|no|LIST`**\
  Whether environment= in `authorized_keys` and the file `~/.ssh/environment` set variables of a session (default no). A LIST of patterns allows only those names. A variable such as `LD_PRELOAD` gets a user around ForceCommand and the command of a key.

- **`PermitUserRC yes|no *`**\
  Whether `~/.ssh/rc` runs before a session (default yes). [sshd(8)](sshd.md) says more.

- **`Port N`**\
  A port to listen on (default 22).

- **`PrintLastLog`**, **`PrintMotd yes|no`**\
  Whether a login shell first shows the last login and `/etc/motd` (default yes). An account with a file `~/.hushlogin` sees neither.

- **`PubkeyAcceptedAlgorithms LIST *`**\
  The signatures that a client may log in with. + in front of LIST adds to OpenSSH's defaults, `-` takes away from them, and ^ puts LIST first. When `-` leaves none, sshd does not start, and ends at SIGHUP, where OpenSSH's goes on with the defaults. That is so for each list of algorithms, also in a Match block. sshd takes ssh-ed25519, ecdsa-sha2-nistp256, ecdsa-sha2-nistp384, ecdsa-sha2-nistp521, rsa-sha2-256, and rsa-sha2-512, those of security keys, which are `sk-ssh-ed25519@openssh.com` and `sk-ecdsa-sha2-nistp256@openssh.com`, and for certificates each of them with `-cert-v01@openssh.com` after it. When LIST names them, it also takes ssh-rsa and `ssh-rsa-cert-v01@openssh.com`, whose hash SHA-1 is broken. `-T` prints none when no key can log in.

- **`PubkeyAuthentication yes|no *`**\
  Whether keys and certificates log in (default yes).

- **`PubkeyAuthOptions none|touch-required|verify-required ... *`**\
  What a login with a key in a security key takes besides what the key and its certificate say (default none): that somebody touched the device, whatever no-touch-required says, or that the user gave its PIN.

- **`RefuseConnection yes|no *`**\
  End the connection once it is known who logs in.

- **`RekeyLimit BYTES [TIME] *`**\
  Agree on new keys after so many bytes, with K, M, or G behind the number, or after this time (defaults 1G and none). They are also due after 2147483648 packets.

- **`RequiredRSASize BITS *`**\
  Refuse smaller RSA keys, of users, of the host, and of authorities, which OpenSSH takes at any size (default 1024).

- **`RevokedKeys FILE *`**\
  Refuse the keys in FILE, and the certificates that authorities among them signed (default none). FILE has one key on each line, where a certificate stands for its key, or is a key revocation list as ssh-keygen `-k` makes it, which can also name certificates by serial number and by name, and keys by their hashes. When FILE cannot be read, a line is not a key, or a list is damaged, every key is refused. An empty text file, or one with comments alone, revokes nothing, while a revocation list that is cut off, even after its first bytes, is damaged.

- **`SetEnv NAME=VALUE ... *`**\
  Variables for the sessions. They take the place of others with the same name, but for `SSH_CLIENT`, `SSH_CONNECTION`, `SSH_TTY`, and `SSH_ORIGINAL_COMMAND`.

- **`StreamLocalBindMask MODE *`**\
  The bits that the file of a forwarded Unix socket does not have (default 0177).

- **`StreamLocalBindUnlink yes|no *`**\
  Whether a Unix socket takes the place of an old one (default no).

- **`Subsystem NAME COMMAND *`**\
  A program for a subsystem, which the account's shell runs. An account whose shell is [nologin(8)](nologin.md) gets no files that way. When COMMAND is internal-sftp, the server's own SFTP server runs without a shell, also for such an account, with the options that COMMAND has: [sftp-server(8)](sftp-server.md) explains them. For example, internal-sftp `-R` lets clients read only. The same server stands in, below the shell, for a program with the name sftp-server that is nowhere: neither at its path nor, for a name without a slash, in a folder of the session's PATH. One that is there runs, and one that the account may not run gives no files. With ChrootDirectory both the shell and the program have to be in that directory, or sshd in the place of the program, under the path that it has outside. The log says when neither is there. internal-sftp needs none of them. Quotes keep a path with spaces together, and then the arguments stand after the quoted path. What the program writes to its standard error goes nowhere. Subsystem lines in a Match block take the place of all others. With no Subsystem line, sshd offers sftp as if the line named a program sftp-server, which OpenSSH does not.

- **`SyslogFacility FACILITY`**\
  The facility of the lines that go to [syslogd(8)](syslogd.md): AUTH, AUTHPRIV, DAEMON, USER, or LOCAL0 to LOCAL7 (default AUTH).

- **`TCPKeepAlive yes|no`**\
  Let the system find out that a client is gone (default yes).

- **`TrustedUserCAKeys FILE *`**\
  The authorities whose certificates log users in, one public key on each line (default none). As in OpenSSH, sshd stops at the first line that is no key. The certificate must be one for users, name the user or a principal of AuthorizedPrincipalsFile or AuthorizedPrincipalsCommand, be within its times, and have a good signature. Its limits force-command and source-address count. One with a limit that sshd does not know, or that is there twice, is refused, and an extension that it does not know changes nothing. It gives a terminal, forwarding, the agent, and the display only when it has permit-pty, permit-port-forwarding, permit-agent-forwarding, and permit-X11-forwarding. An authority of one account can instead stand in its `authorized_keys`, as [sshd(8)](sshd.md) says.

- **`UnusedConnectionTimeout TIME *`**\
  End a connection that has had no session for this long (default none).

- **`UseDNS yes|no`**\
  Whether sshd looks up the name of a client (default no). The name counts only when its own addresses have that of the client. AllowUsers, DenyUsers, and from= then match it as well as the address. Match Host matches the name alone, and the address only of a client without one, so that a rule for an address belongs in Match Address. utmp(5) and "Last login" have the name, as far as `-u` of sshd allows. The log keeps the address. A name service that does not answer makes logins slow.

- **`UsePAM yes|no`**\
  Whether the rules of [pam.d(5)](pam.d.5.md) decide who gets in, beside sshd's own checks (default no). [sshd(8)](sshd.md) says how, under "With the rules of PAM". If the modules cannot give more groups or other credentials to a user who came in with a key, the log says so and the login goes on, because it is the account step that refuses a key.

- **`VersionAddendum TEXT|none`**\
  Text after the version that sshd tells each client (default none).

- **`X11Forwarding yes|no *`**\
  Whether programs here can use the display of a client that offers it (default no). Debian's own `sshd_config` says yes. The display of the client is then open to everyone who is root here.

- **`X11DisplayOffset N *`**\
  The first number of a display to try (default 10). Display 10 is port 6010. The numbers end at 999.

- **`X11UseLocalhost yes|no *`**\
  With yes, only programs of this machine reach the display (default). With no, sshd listens at all addresses, and DISPLAY has the name of the machine.

- **`XAuthLocation FILE`**\
  Where xauth(1) is (default `/usr/bin/xauth`). Without it there, clients get no X11 forwarding.

- **`Ciphers`**, **`MACs`**, **`KexAlgorithms`**, **`HostKeyAlgorithms LIST`**\
  What a client can choose from, written like PubkeyAcceptedAlgorithms. The defaults are the ciphers `chacha20-poly1305@openssh.com`, `aes128-gcm@openssh.com`, `aes256-gcm@openssh.com`, aes128-ctr, aes192-ctr, and aes256-ctr; the MACs `umac-64@openssh.com`, `umac-128@openssh.com`, hmac-sha2-256, hmac-sha2-512, and hmac-sha1, and the `-etm@openssh.com` form of each; the exchanges mlkem768x25519-sha256, sntrup761x25519-sha512, curve25519-sha256, ecdh-sha2-nistp256, ecdh-sha2-nistp384, and ecdh-sha2-nistp521; and the signatures of PubkeyAcceptedAlgorithms.

  When a list names them, sshd also has more exchanges: diffie-hellman-group14-sha256, diffie-hellman-group16-sha512, diffie-hellman-group18-sha512, and diffie-hellman-group-exchange-sha256; and for old clients some that are weak: the ciphers aes128-cbc, aes192-cbc, aes256-cbc, and 3des-cbc; the MACs hmac-sha1-96, hmac-md5, and hmac-md5-96, and the `-etm@openssh.com` form of each; the exchanges diffie-hellman-group14-sha1, diffie-hellman-group-exchange-sha1, and diffie-hellman-group1-sha1; and the signature ssh-rsa. The group of an exchange that leaves it to the server is one of RFC 7919.

HostbasedAcceptedAlgorithms restricts what sshd never does, and so always holds: there are no logins by host.

## Lines that get a warning

- **`UsePAM yes`**, **`PAMServiceName`**, **`without rules`**\
  On a system without the rules of [pam.d(5)](pam.d.5.md), sshd makes its own checks of an account and its password, as [login(1)](login.md) does. All that UsePAM yes changes there is that keyboard-interactive asks for the password.

- **`DebianBanner yes`**\
  The version of the server does not name Debian.

- **`FingerprintHash MD5`**\
  The log has SHA-256 fingerprints.

- **`HostbasedAuthentication yes`**, **`HostbasedUsesNameFromPacketOnly`**, **`IgnoreRhosts`**, **`IgnoreUserKnownHosts`**

- **`SecurityKeyProvider`**, **`SshdSessionPath`**, **`SshdAuthPath`**

- **`UseBlocklist yes`**\
  Only FreeBSD's sshd has this keyword, and only there is it known. sshd tells blocklistd(8) nothing.

- **`StrictModes no`**\
  sshd always checks the modes and owners of key files.

sshd also warns about the keywords that OpenSSH calls deprecated or unsupported, such as UsePrivilegeSeparation, and leaves Protocol out without a word.

## Lines that stop the start

- **`UsePAM yes`**, **`on FreeBSD without rules`**\
  The system has no rules of PAM, neither in `/etc` nor in `/usr/local/etc`. A configuration without a UsePAM line stops the start there too, because it means yes on FreeBSD. Write UsePAM no, and PasswordAuthentication yes if users log in with passwords.

- **`HostKeyAlgorithms`**\
  A list without any algorithm that sshd has. The message names those.

- **`AuthenticationMethods`**\
  Lists that all ask for a method that is turned off or that sshd does not have.

- **`Match Version`**, **`Match RDomain`**

- **`Subsystem sftp`**, **`ForceCommand internal-sftp`**\
  Options that [sftp-server(8)](sftp-server.md) refuses.

An unknown keyword, a value that is not one, and a Match block with a keyword that is for the whole server stop the start too, as in OpenSSH.

## Where it works

On FreeBSD some defaults are other ones, as the sshd of that system has them: PasswordAuthentication no, PermitRootLogin no, UsePAM yes, PidFile `/var/run/sshd.pid`, and XAuthLocation `/usr/local/bin/xauth`. So passwords come with the questions of PAM. With UsePAM no the rules in `/etc/pam.d/sshd` are not applied, and only PasswordAuthentication yes lets users in with a password. [sshd(8)](sshd.md) says more under [Where it works](#where-it-works).

## Files

`/etc/ssh/sshd_config`, `/etc/ssh/ssh_host_*_key`, `~/.ssh/authorized_keys`, `~/.ssh/environment`, `~/.ssh/rc`, `/etc/ssh/sshrc`, `~/.hushlogin`, `/etc/motd`

## Related

[sshd(8)](sshd.md), [sftp-server(8)](sftp-server.md), shadow(5), [ssh-agent(1)](ssh-agent.md), [syslogd(8)](syslogd.md)

[Manual page](../../userland/man/pages/man5/sshd_config.5) · [All commands](README.md)
