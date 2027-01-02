<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/ssh_config.5. Do not edit it by hand. -->

# ssh\_config

Settings of the SSH client.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Description](#description) · [Blocks](#blocks) · [The connection](#the-connection) · [Trust in hosts](#trust-in-hosts) · [Logins](#logins) · [The session](#the-session) · [Forwarding](#forwarding) · [Algorithms](#algorithms) · [Tokens](#tokens) · [Limits](#limits) · [Related](#related)

## Examples

An old device that knows only algorithms from before 2010:

```
Host switch
    KexAlgorithms +diffie-hellman-group14-sha1
    HostKeyAlgorithms +ssh-rsa
    PubkeyAcceptedAlgorithms +ssh-rsa
    Ciphers +aes128-cbc
```

A short name for a server that is behind another one:

```
Host db
    HostName db.internal
    User una
    ProxyJump gate.example.com
    LocalForward 5432 localhost:5432

Host *
    ServerAliveInterval 60
    HashKnownHosts yes
```

See what counts for it.

```sh
ssh -G db
```

## Description

ssh takes its settings from the command line, then from `~/.ssh/config`, and then from `/etc/ssh/ssh_config`. The first value of a keyword counts, so what is for one host comes first in a file, and what is for all comes last. ssh `-F` FILE reads FILE in place of both, and ssh `-G` HOST shows what counts for HOST.

Each line has a keyword and its arguments. The case of a keyword does not matter, and one = may stand between the two. Blank lines and lines that start with # are left out, and so is the rest of a line after a word that starts with #. Quotes keep the spaces of an argument together. A line with an unknown keyword or a wrong value is an error, and ssh does not connect.

`~/.ssh/config` has to be yours or root's, and nobody else may write to it. The same goes for each file that Include names. A group may write to them when it has the number of your account and you alone are in it, by the rules of [sshd(8)](sshd.md). Only root can read `/etc/gshadow`, so for everybody else ssh looks for a password and members of the group in `/etc/group` alone.

## Blocks

Lines before the first Host or Match are for every host. After one, they are for the hosts that it names, up to the next one.

- **`Host PATTERN...`**\
  For the hosts that a pattern matches, as they are on the command line. In a pattern, \* stands for any text and ? for one character. A pattern that starts with ! takes hosts out, whatever else matches.

- **`Match CONDITION...`**\
  When all conditions hold. ! before one turns it around.

  - **`all`**\
    Always.

  - **`host LIST`**\
    The host, after HostName.

  - **`originalhost LIST`**\
    The host as it is on the command line.

  - **`user LIST`**\
    The user on the server.

  - **`localuser LIST`**\
    The user of ssh.

  - **`tagged TAG`**\
    The name that `-P` or an earlier Tag gave.

  - **`command TEXT`**\
    The command for the server.

  - **`sessiontype LIST`**\
    shell, exec for a command, subsystem, or none.

  - **`localnetwork LIST`**\
    A network, such as 192.0.2.0/24, in which this computer has an address.

  - **`version LIST`**\
    The version of this ssh, such as `Wonderland_0.1.0`.

  - **`exec COMMAND`**\
    The command, which your shell runs, ends with status 0. It does not run when an earlier condition fails.

  - **`final`**, **`canonical`**\
    This is the second time that the files are read. That happens when CanonicalizeHostname asks for it, or when final is in one of them. Host and Match host then look at the name that the first time led to, and what the first time set stays.

  A LIST has patterns with commas between them. A condition with spaces needs quotes.

- **`Include FILE...`**\
  Read other files here. A name can have the patterns of the shell, and \~ and tokens. Without a / at its start it is in `~/.ssh`, or in `/etc/ssh` for a line of the system's file, where \~ is an error. A file that is not there is no error.

## The connection

- **`HostName`**\
  The real name or the address of the host, when the one on the command line is a short one. %h in it is that name.

- **`Port`**\
  The port of the server. It is 22 otherwise.

- **`CanonicalizeHostname`**\
  yes: look for the whole name of a host that you name by its first part, and read the files again for that name. ssh puts each of CanonicalDomains behind the name, and the first one that DNS knows counts. ssh then connects to the address that it found. An address stays as it is. So does a name with a dot at its end, without the dot. With ProxyJump or ProxyCommand, only always looks for the name. It is no otherwise.

- **`CanonicalDomains`**\
  The domains to try, with spaces between them.

- **`CanonicalizeMaxDots`**\
  A name with more dots than this is whole already. It is 1 otherwise.

- **`CanonicalizeFallbackLocal`**\
  no: end with an error when no domain has the name. yes, the usual value, leaves the name to the system.

- **`CanonicalizePermittedCNAMEs`**\
  Which aliases ssh may follow to another name, as SOURCES:TARGETS with a list of patterns on each side, such as `*.a.example.com:*.b.example.com`. \* alone lets each name lead to any other. Without a line, or with none, a name never leads to another one. ssh follows none to a name with other characters than letters, digits, `-`, `_`, and dots.

- **`User`**\
  The name to log in with. It is your own otherwise.

- **`AddressFamily`**\
  any, inet for IPv4 only, or inet6 for IPv6 only.

- **`BindAddress`**\
  Connect from this address.

- **`BindInterface`**\
  Connect from an address of this network interface.

- **`ConnectTimeout`**\
  How long to wait for the connection and the first steps of the protocol, in seconds or as in 1m30s. The time that you take to answer a question does not count. Without ConnectTimeout, the system's limit counts. When a host has several addresses, the next one starts a quarter of a second after one that does not answer, and the first connection counts.

- **`ConnectionAttempts`**\
  How often to try, once a second. It is 1 otherwise.

- **`ProxyCommand`**\
  Connect through a command: what it reads and writes is the connection. Your shell starts it. It can have %h, %n, %p, and %r. none turns off a later line.

- **`ProxyUseFdpass`**\
  yes: the command makes the connection, hands it to ssh, and ends, as [nc(1)](nc.md) with `-F` does. Then nothing stands between ssh and the server. It is no otherwise.

- **`ProxyJump`**\
  Connect by way of other hosts, with commas between them, as with `-J`. Of ProxyJump and ProxyCommand, the first counts. In a block for many hosts, one of those in between can be the host that ssh connects to: only those before it count then.

- **`TCPKeepAlive`**\
  yes, or no: let the system find out that the other side is gone.

- **`ServerAliveInterval`**\
  Ask the server for a sign of life after so many seconds without one. 0, the usual value, never does, and with BatchMode it is 300.

- **`ServerAliveCountMax`**\
  End the connection after so many without an answer. It is 3 otherwise.

- **`IPQoS`**\
  The mark for packets of a session with a terminal, and one for all others, such as af21, cs1, le, a number, or none. It is ef and cs1 otherwise. The older names lowdelay, throughput, and reliability count as none.

- **`Compression`**\
  yes, or no: compress what goes both ways.

- **`RekeyLimit`**\
  Agree on new keys after so much data, such as 1G, and after so much time, such as 1h. default and none are values too.

- **`VersionAddendum`**\
  Text that ssh adds to its name for the server.

- **`ControlMaster`**\
  yes is `-M`, and ask is `-MM`: let others share this connection. auto: use the connection that is there, or be the first to make one for others. autoask is the same, and asks as ask does. [ssh(1)](ssh.md) describes them under Shared connections.

- **`ControlPath`**\
  The socket of a shared connection, or none. It needs a name of its own for each server and user, such as `~/.ssh/%C`.

- **`ControlPersist`**\
  With ControlMaster, keep the connection in the background after the first session. yes or 0 keeps it until ssh `-O` exit, and a TIME until nobody has used it for so long.

## Trust in hosts

- **`StrictHostKeyChecking`**\
  What happens with a server that no file has, and with one whose key is another now.

  - **`ask`**\
    Ask about a new one, and refuse a changed one. This is the usual value.

  - **`accept-new`**\
    Write a new one down without a question, and refuse a changed one.

  - **`yes`**\
    Refuse both.

  - **`no`**, **`off`**\
    Write a new one down, and connect to a changed one after a warning. There are no passwords, no questions of the server, no forwarding, and no agent for the changed one. Someone who stands between you and the server gets in with this value.

- **`UserKnownHostsFile`**\
  Your files of known hosts. New keys go to the first one. It is `~/.ssh/known_hosts` and `~/.ssh/known_hosts2` otherwise. none has no file.

- **`GlobalKnownHostsFile`**\
  Those of the system: `/etc/ssh/ssh_known_hosts` and `/etc/ssh/ssh_known_hosts2` otherwise.

- **`KnownHostsCommand`**\
  A program whose output counts like a file of known hosts, for keys that are kept in some other place. Give its whole path. ssh starts it without a shell, once before it asks the server for a kind of key, and again with each key to check. %I tells it why, as [Tokens](#tokens) says. Keys that it knows are not written to your file. A program that fails ends the connection. none has no program.

- **`CheckHostIP`**\
  yes: check the key under the address of the host too, and write new keys down for both. That finds an address that has gone to another host, and a name that leads to a wrong address. A changed key at the address alone counts as `StrictHostKeyChecking` says. An address of this computer, a certificate, and a connection through ProxyJump or ProxyCommand have no such check. It is no otherwise.

- **`VerifyHostKeyDNS`**\
  Compare the key with the SSHFP records of the host in DNS, which ssh-keygen `-r` makes. yes trusts a key that is there without a look at the files, but only when the name server says that it has checked the signatures of the zone, and `/etc/resolv.conf` has `options trust-ad`. Everyone between you and that name server can forge its word, so it should be on this computer or on a network that you trust. Other answers, and all answers with ask, are shown with the question about a new host. A key that is not the one in DNS gets a warning, and your files decide. It is no otherwise.

- **`VisualHostKey`**\
  yes: draw the key of the host under its fingerprint, at each login and in the question about a new host. A picture that looks different from last time is easier to see than a letter that does. It is no otherwise.

- **`HashKnownHosts`**\
  yes: write hashes in place of the names of new hosts, so that nobody can read them in the file. It is no otherwise.

- **`HostKeyAlias`**\
  The name under which the key of the host is written and looked up. When HostName is an address, a login with a ticket of Kerberos tries this name first.

- **`HostKeyAlgorithms`**\
  The kinds of host keys to accept, the best one first. Kinds that the files have for the host come first otherwise.

- **`CASignatureAlgorithms`**\
  How the certificate of a host may be signed.

- **`RequiredRSASize`**\
  Refuse RSA keys with fewer bits. It is 1024 otherwise.

- **`RevokedHostKeys`**\
  A file with keys that count no longer: public keys, one in a line, or a key revocation list as [ssh-keygen(1)](ssh-keygen.md) `-k` makes it. When it cannot be read, a line is not a key, or a list is damaged, no host is trusted. An empty text file revokes nothing.

- **`UpdateHostKeys`**\
  Once logged in, write down other keys that the server proves to have, and take out those that it has no more. yes, no, or ask. ask is for a shell on a terminal, and does nothing with a command or BatchMode. It is yes, and no when UserKnownHostsFile names files.

- **`NoHostAuthenticationForLocalhost`**\
  yes: do not check the key of this computer.

- **`FingerprintHash`**\
  sha256, or md5, for the fingerprints that ssh shows.

### Lines of known\_hosts

```
    [MARKER] HOSTS KIND KEY [COMMENT]
```

HOSTS has names, addresses, and patterns, with commas between them. ! before one takes it out. A host with another port than 22 is \[HOST]:PORT. |1|SALT|HASH stands for one hashed name. MARKER is one of these:

- **`@cert-authority`**\
  KEY is that of an authority. A host with a certificate of it is trusted, when the certificate has its name and its time has not run out.

- **`@revoked`**\
  KEY counts no longer, whatever other lines say.

## Logins

- **`IdentityFile`**\
  A key to log in with. Each line adds one. none has no key. It can be a public key, or have the public one next to it in FILE.pub: ssh then knows whether the server wants the key before it asks for a passphrase.

- **`CertificateFile`**\
  A certificate for one of the keys. Each line adds one. With such a line, also with none, ssh does not look for the certificate KEY-cert.pub beside a key.

- **`IdentitiesOnly`**\
  yes: use only the keys of IdentityFile and CertificateFile, even when the agent has more. A server that allows few attempts needs it.

- **`IdentityAgent`**\
  The socket of the agent, `SSH_AUTH_SOCK`, a variable as `$NAME`, or none.

- **`AddKeysToAgent`**\
  yes: give the agent each key that ssh opens from a file, so that you type its passphrase once. ask: ask before that, by the program of `SSH_ASKPASS`. confirm: the agent asks before each use of the key, and confirm with a time after it lets the agent forget the key after that. A time alone, such as 1h, does only that. It is no otherwise. A certificate stays with its file.

- **`PreferredAuthentications`**\
  What to try, in this order: gssapi-keyex, gssapi-with-mic, publickey, keyboard-interactive, and password.

- **`PubkeyAuthentication`**, **`KbdInteractiveAuthentication`**, **`PasswordAuthentication`**\
  yes, or no. With yes, a login with a key also names the key of the host in what it signs, when the server knows such logins. An agent needs that for keys that [ssh-add(1)](ssh-add.md) limits to some hosts. PubkeyAuthentication can also be host-bound, which is the same as yes, and unbound, which leaves the host out.

- **`GSSAPIAuthentication`**\
  yes: log in with a ticket of Kerberos, as KERBEROS in [ssh(1)](ssh.md) says. It is no otherwise.

- **`GSSAPIKeyExchange`**\
  yes: have a ticket prove who the server is, in the place of its key, and log in with it. It is no otherwise.

- **`GSSAPIDelegateCredentials`**\
  yes: give the server a ticket that it can use as you, if its key or an exchange with a ticket proves who it is. It is no otherwise. KERBEROS in [ssh(1)](ssh.md) says more.

- **`GSSAPIClientIdentity`**\
  Which of your users in Kerberos to be, such as `una@EXAMPLE.COM`. A text that is not such a name is an error, and no ticket is used.

- **`GSSAPIServerIdentity`**\
  The name of the host that the ticket is for, in the place of HostName, HostKeyAlias, and what DNS says.

- **`GSSAPITrustDns`**\
  yes: log in with a ticket for the name that DNS has for the address of the server. It is no otherwise, and then DNS names the server only as KERBEROS in [ssh(1)](ssh.md) says: a login at a server that is proven follows an alias, but not the name of an address. `Whoever can change the answers of DNS can choose the server with yes,` so GSSAPIServerIdentity is the better way to a server with another name. The key of the host is checked first in any case, unless GSSAPIKeyExchange has a ticket for the name that you gave.

- **`GSSAPIRenewalForcesRekey`**\
  yes: when your tickets are renewed, exchange keys again, so that the server gets the new one. It needs GSSAPIKeyExchange. It is no otherwise.

- **`SecurityKeyProvider`**\
  Where the security key is: internal, which is usual and takes the one that is plugged in, the path of a device, such as `/dev/hidraw3` or `/dev/u2f/0`, its number on macOS, which [ssh-keygen(1)](ssh-keygen.md) tells about, or the socket of a program that acts as one. `$NAME` takes it from the environment.

- **`PKCS11Provider`**\
  The smart card with keys for the login: internal, which takes the one in the reader, the beginning of the name of a reader, or the socket of a program that acts as one. It is none otherwise. The card has to be one for identities (PIV), and no library is loaded.

- **`KbdInteractiveDevices`**\
  What to name to the server as the way in which it should ask.

- **`PubkeyAcceptedAlgorithms`**\
  The algorithms for logins with a key.

- **`NumberOfPasswordPrompts`**\
  How often to ask for a password or a passphrase. It is 3 otherwise.

- **`BatchMode`**\
  yes: ask nothing. A login that would need an answer fails. Only AddKeysToAgent ask still asks, as in the original: leave it out where nobody is there to answer.

## The session

- **`RequestTTY`**\
  no, yes, force, or auto, which is a terminal for a shell. yes is `-t`, and force is `-tt`.

- **`RemoteCommand`**\
  The command to run on the server, when the command line has none.

- **`SessionType`**\
  none is `-N`, subsystem is `-s`, and default is a shell or a command.

- **`StdinNull`**\
  yes is `-n`.

- **`ForkAfterAuthentication`**\
  yes is `-f`.

- **`SendEnv`**\
  Send the variables whose names match these patterns. The server decides which it takes. `-PATTERN` takes back what earlier lines name.

- **`SetEnv`**\
  Send variables with these values, as in `NAME=VALUE`. The first SetEnv line counts.

- **`EscapeChar`**\
  The key that starts an escape: a character, ^ and a letter, or none. It is \~ otherwise.

- **`ObscureKeystrokeTiming`**\
  yes, the usual value, hides the rhythm of your typing from whoever sees the packets. In a session with a terminal, keys go out at a steady beat, about every 20 milliseconds, with messages of the same length between them and for 1 to 2.5 seconds after the last one. interval:80 makes that 80 milliseconds, and no sends each key as you type it. See [Limits](#limits).

- **`EnableEscapeCommandline`**\
  yes: \~C opens a line for commands.

- **`PermitLocalCommand`**, **`LocalCommand`**\
  With yes, your shell runs LocalCommand here once you are logged in.

- **`LogLevel`**\
  QUIET, FATAL, ERROR, INFO, VERBOSE, DEBUG, DEBUG2, or DEBUG3. `-q` and `-v` set it too. QUIET, FATAL, and ERROR hide the text that a server shows before the login.

- **`LogVerbose`**\
  Show every message from these places in the source of ssh, whatever LogLevel says, with the place in front of it. A value is a list of patterns for FILE::LINE, as in trust.rs:\*. \*:\* shows all. none shows no more than LogLevel does.

- **`SyslogFacility`**\
  Where in the log of the system the messages go that `-y` sends there: DAEMON, USER, AUTH, AUTHPRIV, or LOCAL0 to LOCAL7. It is USER otherwise.

- **`Tag`**\
  A name for a later Match tagged.

- **`IgnoreUnknown`**\
  Patterns of keywords that are no error when ssh does not know them.

## Forwarding

- **`LocalForward`**\
  Listen at the first argument, and connect from the server to the second one, as with `-L`. Each line adds one.

- **`RemoteForward`**\
  Listen on the server, and connect from here, as with `-R`. With one argument, programs there can use it with SOCKS.

- **`DynamicForward`**\
  Listen here for programs of SOCKS, as with `-D`.

- **`GatewayPorts`**\
  yes: other computers can connect to the ports of LocalForward and DynamicForward that name no address.

- **`PermitRemoteOpen`**\
  Where RemoteForward with SOCKS may connect to, as HOST:PORT: any, none, or places. \* stands for any port.

- **`ExitOnForwardFailure`**\
  yes: end the connection when ssh or the server cannot listen for a forwarding, or has no device for a tunnel.

- **`Tunnel`**\
  yes or point-to-point: carry packets between a network device here and one on the server. ethernet: carry Ethernet frames, which macOS has no device for. It is no otherwise. See Tunnels in [ssh(1)](ssh.md).

- **`TunnelDevice`**\
  The numbers of the two devices, as LOCAL\[:REMOTE]. any is for the next free one, and usual for both.

- **`ClearAllForwardings`**\
  yes: forward nothing, whatever other lines and options say.

- **`StreamLocalBindMask`**\
  The mode bits, in octal, that the file of a socket does not get. It is 0177 otherwise.

- **`StreamLocalBindUnlink`**\
  yes: remove a file that is where a socket should be.

- **`ForwardAgent`**\
  yes, no, or the socket of another agent, as a path or `$NAME`. [ssh(1)](ssh.md) says at `-A` what is dangerous about it.

- **`ForwardX11`**\
  yes: let programs on the server use your display, as with `-X`. [ssh(1)](ssh.md) says there what is dangerous about it.

- **`ForwardX11Trusted`**\
  yes, which is the usual value, as with Debian's ssh: these programs can do all that programs here can. no: the display treats them as untrusted. ssh then has xauth(1) make a cookie for them, for which the display needs the extension SECURITY.

- **`ForwardX11Timeout`**\
  How long untrusted programs can begin to use the display, counted from the start of the session, also of one that shares a connection: a time such as 20m, which is the usual one. 0 is without an end.

- **`XAuthLocation`**\
  Where xauth(1) is (usually `/usr/bin/xauth`). On macOS, /opt/X11/bin/xauth stands for the usual one when it is there.

- **`ChannelTimeout`**\
  Close what is idle for some time, as `KIND=TIME`. A KIND is session:shell, session:command, session:subsystem:NAME, direct-tcpip, `direct-streamlocal@openssh.com`, forwarded-tcpip, `forwarded-streamlocal@openssh.com`, agent-connection, x11-connection, tun-connection, or a pattern. global is for all of them together. session alone fits none of these, as in the original, and session:\* fits each session.

## Algorithms

- **`Ciphers`**, **`MACs`**, **`KexAlgorithms`**\
  What to offer, with commas between the names and the best one first. A list that starts with + adds to the usual one, one with ^ puts its names at the head of it, and one with `-` takes them out. ssh `-Q` shows the names. The same goes for HostKeyAlgorithms, PubkeyAcceptedAlgorithms, HostbasedAcceptedAlgorithms, and CASignatureAlgorithms. Names that ssh knows and lacks are left out. A list with nothing else is an error. When `-` takes out every name, ssh connects and then ends, because nothing is left that both sides have. Only MACs can be empty for a cipher that needs none.

The usual lists:

- Ciphers: `chacha20-poly1305@openssh.com`, `aes128-gcm@openssh.com`, `aes256-gcm@openssh.com`, aes128-ctr, aes192-ctr, and aes256-ctr
- MACs: `umac-64-etm@openssh.com`, `umac-128-etm@openssh.com`, `hmac-sha2-256-etm@openssh.com`, `hmac-sha2-512-etm@openssh.com`, `hmac-sha1-etm@openssh.com`, `umac-64@openssh.com`, `umac-128@openssh.com`, hmac-sha2-256, hmac-sha2-512, and hmac-sha1
- KexAlgorithms: mlkem768x25519-sha256 and sntrup761x25519-sha512, which also hold against quantum computers, curve25519-sha256, ecdh-sha2-nistp256, ecdh-sha2-nistp384, ecdh-sha2-nistp521, diffie-hellman-group-exchange-sha256, diffie-hellman-group16-sha512, diffie-hellman-group18-sha512, and diffie-hellman-group14-sha256
- Keys: ssh-ed25519, ecdsa-sha2-nistp256, ecdsa-sha2-nistp384, ecdsa-sha2-nistp521, `sk-ssh-ed25519@openssh.com`, `sk-ecdsa-sha2-nistp256@openssh.com`, rsa-sha2-512, and rsa-sha2-256, and certificates of each
- GSSAPIKexAlgorithms, which counts with GSSAPIKeyExchange: gss-group14-sha256-, gss-group16-sha512-, gss-nistp256-sha256-, gss-curve25519-sha256-, gss-group14-sha1-, and gss-gex-sha1-. ssh also has gss-group1-sha1-, which is weak. The list takes no +, ^, or `-`.

Old servers and devices can need one of these. Each is weak, so name it only in the block of the host that has nothing better:

- Ciphers: aes128-cbc, aes192-cbc, aes256-cbc, and 3des-cbc
- MACs: hmac-sha1-96, hmac-md5, and hmac-md5-96, and the `-etm@openssh.com` form of each
- KexAlgorithms: diffie-hellman-group14-sha1, diffie-hellman-group-exchange-sha1, and diffie-hellman-group1-sha1
- Keys: ssh-rsa, which is a signature with SHA-1 by a key of RSA, and `ssh-rsa-cert-v01@openssh.com`

## Tokens

In a value, these stand for something else:

```
    %%   a percent sign
    %C   a hash of %l, %h, %p, %r, and %j
    %d   your home directory
    %h   the host, after HostName
    %i   your user ID
    %j   the last host of ProxyJump, without its user and port
    %k   HostKeyAlias, or the host of the command line
    %L   the name of this computer without its domain
    %l   the name of this computer
    %n   the host of the command line
    %p   the port
    %r   the user on the server
    %u   your user name
```

KnownHostsCommand has all of these, and:

```
    %H   the name or the address to look for, as in a line of known_hosts
    %I   why it runs: ORDER before the server shows a key, HOSTNAME for
         its name, or ADDRESS for its address with CheckHostIP
    %f   the fingerprint of the key, or NONE with ORDER
    %K   the key in base64, or NONE
    %t   the kind of the key, such as ssh-ed25519, or NONE
```

They count in CertificateFile, ControlPath, IdentityAgent, IdentityFile, Include, LocalCommand, LocalForward and RemoteForward with sockets, Match exec, RemoteCommand, RevokedHostKeys, and UserKnownHostsFile. User has them without %r and %C, HostName has %h, and ProxyCommand has %h, %n, %p, and %r. The same values, other than HostName, ProxyCommand, LocalCommand, RemoteCommand, and Match exec, can have `${NAME}` for a variable of the environment. \~ at the start of a path is your home directory, and \~NAME that of another user.

## Limits

ssh knows every keyword of OpenSSH 10.0, and reads the values as it does. With HostbasedAuthentication yes, ssh says that it has no login by host, and does not connect: that would need a program beside ssh that runs as root and signs with the key of this computer. EnableSSHKeysign and HostbasedAcceptedAlgorithms, which are about it, change nothing.

Three checks are stricter than the original's. A key with the mark `@revoked` in a file of known hosts is refused even when VerifyHostKeyDNS finds it in DNS, and also when only a line about the address has the mark and CheckHostIP is on. When the address of a new host has another key in the files, ssh writes the new host down only if the connection goes on. The original writes it down first, and its key then counts as known.

LogVerbose names files and lines of this ssh, which are not those of OpenSSH, and a place has no name of a function.

ObscureKeystrokeTiming sends a message in place of a key that the server answers, when it says that it has one for this (`ping@openssh.com`). Any other server gets a request that none knows, and says no to it, as RFC 4254 asks of it. A server that hangs up at such a request needs no here. The length of a message still tells a key with several bytes, such as an arrow, from a letter, and with Compression it can tell a key from what stands in its place. More than 64 bytes at once, as from a paste, go out without all this.

On macOS, UseKeychain is no error, and changes nothing: only the system's own ssh asks the key chain for the passphrase of a key. The agent of macOS, which every window has, can hold such keys for both:

```
/usr/bin/ssh-add --apple-use-keychain ~/.ssh/id_ed25519
```

On other systems, IgnoreUnknown UseKeychain lets ssh read such a file.

Match version compares with the name of this ssh, and not with one that starts with OpenSSH.

Older names of keywords work: ChallengeResponseAuthentication, HostbasedKeyTypes, PubkeyAcceptedKeyTypes, and others. Keywords that OpenSSH dropped, such as Protocol, are left out, some of them with a warning.

## Related

[ssh(1)](ssh.md), [sshd\_config(5)](sshd_config.5.md)

[Manual page](../../userland/man/pages/man5/ssh_config.5) · [All commands](README.md)
