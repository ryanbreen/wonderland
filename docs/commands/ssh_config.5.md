<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/ssh_config.5. Do not edit it by hand. -->

# ssh\_config

Settings of the SSH client.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Description](#description) · [Blocks](#blocks) · [The connection](#the-connection) · [Trust in hosts](#trust-in-hosts) · [Logins](#logins) · [The session](#the-session) · [Forwarding](#forwarding) · [Algorithms](#algorithms) · [Tokens](#tokens) · [Limits](#limits) · [Related](#related)

## Examples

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

`~/.ssh/config` has to be yours or root's, and nobody else may write to it. The same goes for each file that Include names. A group may write to them when it has the number of your account, and `/etc/group` and `/etc/passwd` name you alone in it.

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
    The files are read a second time, when final is in one of them, and this is that time.

  A LIST has patterns with commas between them. A condition with spaces needs quotes.

- **`Include FILE...`**\
  Read other files here. A name can have the patterns of the shell, and \~ and tokens. Without a / at its start it is in `~/.ssh`, or in `/etc/ssh` for a line of the system's file, where \~ is an error. A file that is not there is no error.

## The connection

- **`HostName`**\
  The real name or the address of the host, when the one on the command line is a short one. %h in it is that name.

- **`Port`**\
  The port of the server. It is 22 otherwise.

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

- **`HashKnownHosts`**\
  yes: write hashes in place of the names of new hosts, so that nobody can read them in the file. It is no otherwise.

- **`HostKeyAlias`**\
  The name under which the key of the host is written and looked up.

- **`HostKeyAlgorithms`**\
  The kinds of host keys to accept, the best one first. Kinds that the files have for the host come first otherwise.

- **`CASignatureAlgorithms`**\
  How the certificate of a host may be signed.

- **`RequiredRSASize`**\
  Refuse RSA keys with fewer bits. It is 1024 otherwise.

- **`RevokedHostKeys`**\
  A file with keys that count no longer: public keys, one in a line, or a list that ssh-keygen `-k` of OpenSSH makes. When it cannot be read, no host is trusted.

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
  A certificate for one of the keys. Each line adds one.

- **`IdentitiesOnly`**\
  yes: use only the keys of IdentityFile and CertificateFile, even when the agent has more. A server that allows few attempts needs it.

- **`IdentityAgent`**\
  The socket of the agent, `SSH_AUTH_SOCK`, a variable as `$NAME`, or none.

- **`AddKeysToAgent`**\
  yes: give the agent each key that ssh opens from a file, so that you type its passphrase once. ask: ask before that, by the program of `SSH_ASKPASS`. confirm: the agent asks before each use of the key, and confirm with a time after it lets the agent forget the key after that. A time alone, such as 1h, does only that. It is no otherwise. A certificate stays with its file.

- **`PreferredAuthentications`**\
  What to try, in this order: publickey, keyboard-interactive, and password.

- **`PubkeyAuthentication`**, **`KbdInteractiveAuthentication`**, **`PasswordAuthentication`**\
  yes, or no. PubkeyAuthentication can also be unbound, which is the same as yes here. host-bound is an error: see [Limits](#limits).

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
  QUIET, FATAL, ERROR, INFO, VERBOSE, DEBUG, DEBUG2, or DEBUG3. `-q` and `-v` set it too.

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
  yes: end the connection when ssh or the server cannot listen for a forwarding.

- **`ClearAllForwardings`**\
  yes: forward nothing, whatever other lines and options say.

- **`StreamLocalBindMask`**\
  The mode bits, in octal, that the file of a socket does not get. It is 0177 otherwise.

- **`StreamLocalBindUnlink`**\
  yes: remove a file that is where a socket should be.

- **`ForwardAgent`**\
  yes, no, or the socket of another agent, as a path or `$NAME`. [ssh(1)](ssh.md) says at `-A` what is dangerous about it.

- **`ChannelTimeout`**\
  Close what is idle for some time, as `KIND=TIME`. A KIND is session:shell, session:command, session:subsystem:NAME, direct-tcpip, `direct-streamlocal@openssh.com`, forwarded-tcpip, `forwarded-streamlocal@openssh.com`, agent-connection, or a pattern. global is for all of them together. session alone fits none of these, as in the original, and session:\* fits each session.

## Algorithms

- **`Ciphers`**, **`MACs`**, **`KexAlgorithms`**\
  What to offer, with commas between the names and the best one first. A list that starts with + adds to the usual one, one with ^ puts its names at the head of it, and one with `-` takes them out. ssh `-Q` shows the names. The same goes for HostKeyAlgorithms, PubkeyAcceptedAlgorithms, HostbasedAcceptedAlgorithms, and CASignatureAlgorithms. Names that ssh knows and lacks are left out. A list with nothing else is an error.

The usual lists:

- Ciphers: `chacha20-poly1305@openssh.com`, `aes128-gcm@openssh.com`, `aes256-gcm@openssh.com`, aes128-ctr, aes192-ctr, and aes256-ctr
- MACs: `hmac-sha2-256-etm@openssh.com`, `hmac-sha2-512-etm@openssh.com`, hmac-sha2-256, and hmac-sha2-512
- KexAlgorithms: mlkem768x25519-sha256, which also holds against quantum computers, curve25519-sha256, ecdh-sha2-nistp256, ecdh-sha2-nistp384, ecdh-sha2-nistp521, diffie-hellman-group-exchange-sha256, and diffie-hellman-group14-sha256
- Keys: ssh-ed25519, ecdsa-sha2-nistp256, ecdsa-sha2-nistp384, ecdsa-sha2-nistp521, rsa-sha2-512, and rsa-sha2-256, and certificates of each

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

They count in CertificateFile, ControlPath, IdentityAgent, IdentityFile, Include, LocalCommand, LocalForward and RemoteForward with sockets, Match exec, RemoteCommand, RevokedHostKeys, and UserKnownHostsFile. User has them without %r and %C, HostName has %h, and ProxyCommand has %h, %n, %p, and %r. The same values, other than HostName, ProxyCommand, LocalCommand, RemoteCommand, and Match exec, can have `${NAME}` for a variable of the environment. \~ at the start of a path is your home directory, and \~NAME that of another user.

## Limits

ssh knows every keyword of OpenSSH 10.0, and reads the values as it does. These ask for something that ssh lacks. With another value than no, none, or their usual one, ssh says so and does not connect:

- CanonicalizeHostname, CheckHostIP, GSSAPIKeyExchange, HostbasedAuthentication, KnownHostsCommand, LogVerbose, PKCS11Provider, ProxyUseFdpass, SecurityKeyProvider, Tunnel, VerifyHostKeyDNS, and VisualHostKey
- PubkeyAuthentication host-bound. A login never names the key of the host, which the agent needs for keys that `ssh-add -h` limits to some hosts. The original logs in without that when the server does not know such logins, and says nothing.
- ForwardX11, when DISPLAY has a value

These only shape one of them, or a login with Kerberos, and change nothing: CanonicalDomains, CanonicalizeFallbackLocal, CanonicalizeMaxDots, CanonicalizePermittedCNAMEs, EnableSSHKeysign, ForwardX11Timeout, ForwardX11Trusted, the other keywords that start with GSSAPI, HostbasedAcceptedAlgorithms, SyslogFacility, TunnelDevice, and XAuthLocation. GSSAPIAuthentication yes, which Debian's `/etc/ssh/ssh_config` has, leaves the other logins as they are.

ObscureKeystrokeTiming sends a request that no server knows in place of a key, and the server says no to it, as RFC 4254 asks of it. A server that hangs up at such a request needs no here. The length of a message still tells a key with several bytes, such as an arrow, from a letter, and with Compression it can tell a key from what stands in its place. More than 64 bytes at once, as from a paste, go out without all this.

Match version compares with the name of this ssh, and not with one that starts with OpenSSH.

Older names of keywords work: ChallengeResponseAuthentication, HostbasedKeyTypes, PubkeyAcceptedKeyTypes, and others. Keywords that OpenSSH dropped, such as Protocol, are left out, some of them with a warning.

## Related

[ssh(1)](ssh.md), [sshd\_config(5)](sshd_config.5.md)

[Manual page](../../userland/man/pages/man5/ssh_config.5) · [All commands](README.md)
