<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ssh.1. Do not edit it by hand. -->

# ssh

Log in on another computer, and run commands there.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in all of its [24 test cases](../../userland/ssh/suite).

> [!NOTE]
> **What's missing:** Readers for smart cards do not work on Breenix. [Limits](#limits) has more.

> [!WARNING]
> This client has had no outside audit. Do not rely on it to protect secrets.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys with a passphrase](#keys-with-a-passphrase) · [Kerberos](#kerberos) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

Log in as una on port 2222.

```sh
ssh -p 2222 una@web.example.com
```

Run a command, and keep its output here.

```sh
ssh web.example.com 'df -h /' > disk.txt
```

Reach the database that only the server can see, at port 5432 of this computer, until you press `^C`.

```sh
ssh -N -L 5432:db.internal:5432 web.example.com
```

Run a program with a window there, and see the window here.

```sh
ssh -X web.example.com xclock
```

Go by way of another host.

```sh
ssh -J gate.example.com db.internal
```

Pack a folder there and unpack it here.

```sh
ssh web.example.com 'tar cz logs' | tar xz
```

Log in once, run two commands over the same connection, and end it.

```sh
ssh -M -S ~/.ssh/%C -f -N web.example.com
ssh -S ~/.ssh/%C web.example.com uptime
ssh -S ~/.ssh/%C web.example.com 'df -h /'
ssh -S ~/.ssh/%C -O exit web.example.com
```

Reach the network 10.1.0.0/24 behind a server, as root at both ends. With `-f`, the prompt is there once the tunnel is.

```sh
ssh -f -w 0:0 root@gate.example.com '
    ip addr add 10.9.0.2 peer 10.9.0.1 dev tun0
    ip link set tun0 up
    sleep 5'
ip addr add 10.9.0.1 peer 10.9.0.2 dev tun0
ip link set tun0 up
ip route add 10.1.0.0/24 via 10.9.0.2
```

## Usage

```
ssh [-46AaCfGgkMNnqsTtVvxy] [-B INTERFACE] [-b ADDRESS] [-c CIPHERS] [-D LISTEN]
    [-E FILE] [-e KEY] [-F FILE] [-I READER] [-i FILE] [-J HOSTS] [-L FORWARD]
    [-l USER] [-m MACS] [-o KEYWORD=VALUE] [-O REQUEST] [-P TAG] [-p PORT] [-R FORWARD]
    [-S PATH] [-W HOST:PORT] [-w TUNNEL] [USER@]HOST [COMMAND [ARGUMENT...]]
ssh -Q KIND
```

ssh connects to an SSH server, checks that it is the one you know, and logs you in. Without a COMMAND you get your shell there, with a terminal. With one, that command runs, and its input, output, and errors are those of ssh. All of it is encrypted.

The server can also be written as `ssh://[USER@]HOST[:PORT]`. Options can stand before the host and after it. The words of COMMAND are joined with spaces, and the shell of your account there reads them, so a word that needs quotes there needs quotes for that shell too.

ssh speaks version 2 of the protocol.

### Which server it is

Every server has a key of its own. ssh looks for it in `~/.ssh/known_hosts`, `~/.ssh/known_hosts2`, `/etc/ssh/ssh_known_hosts`, and `/etc/ssh/ssh_known_hosts2`.

A server that none of them has is new. ssh shows the fingerprint of its key and asks whether to go on. Get the fingerprint from someone who runs the server, and compare the two. You can also type or paste the right fingerprint as the answer. Then ssh writes the key to `~/.ssh/known_hosts`.

When a server has another key than the file says, ssh warns and does not connect. Either the server was set up again, or someone stands between you and it. Ask first. Then take the line out of the file that the warning names, and connect again.

[ssh\_config(5)](ssh_config.5.md) describes the lines of the file, hashed names, certificates of servers, revoked keys, and StrictHostKeyChecking, which says what happens without a question.

### Logins

ssh tries what the server allows, in this order: tickets of Kerberos, if a setting asks for them, keys, questions of the server (keyboard-interactive), and a password.

The keys are those of your agent (see [ssh-agent(1)](ssh-agent.md)), when `SSH_AUTH_SOCK` names one, and the files `~/.ssh/id_rsa`, `~/.ssh/id_ecdsa`, `~/.ssh/id_ecdsa_sk`, `~/.ssh/id_ed25519`, and `~/.ssh/id_ed25519_sk`, or those that `-i` and IdentityFile name. A file has to be yours alone: when others can read it, it is not used. A certificate for a key is in the file with the same name and `-cert.pub` at its end.

A key whose kind ends in `-sk` is in a security key, and its file only tells which one. ssh says so when you have to touch the device, and asks for its PIN when the key needs it. [ssh-keygen(1)](ssh-keygen.md) makes such keys, and says who may use the device.

A smart card for identities (PIV) has keys too. `-I` internal, or PKCS11Provider in [ssh\_config(5)](ssh_config.5.md), offers those of the card in the reader, and ssh asks for its PIN when one of them has to sign. A wrong PIN goes to the card once, because a few of them lock it. The ways to a reader are those in [gpg-agent(1)](gpg-agent.md).

ssh tells the agent which server it is connected to, for keys that [ssh-add(1)](ssh-add.md) limits to some hosts.

A passphrase, a password, and the answer to a question come from the terminal and are not shown there. No option takes one. Without a terminal, or as `SSH_ASKPASS_REQUIRE` says, the program that `SSH_ASKPASS` names asks for it.

### Escapes

With a terminal, ssh reads some keys itself: \~ as the first key in a line, and then one of these.

- **`~.`**\
  End the connection.

- **`~^Z`**\
  Stop ssh, and go back to the shell that started it.

- **`~&`**\
  Go on in the background until the last forwarded connection ends.

- **`~#`**\
  List the forwarded connections.

- **`~B`**\
  Send a break.

- **`~R`**\
  Agree on new keys for the connection.

- **`~V`**, **`~v`**\
  Show fewer messages, or more.

- **`~C`**\
  With EnableEscapeCommandline, open a line for commands: `-L`, `-R`, and `-D` add a forwarding, and `-KL`, `-KR`, and `-KD` end one.

- **`~?`**\
  List these keys.

- **`~~`**\
  Send one \~.

### Shared connections

Several runs of ssh can share one connection. Only the first one logs in, and the others begin at once. `-M` makes ssh a master, which listens at the socket of `-S` or ControlPath. Another ssh with the same path uses its connection, and makes one of its own when no master is there. With ControlMaster auto in [ssh\_config(5)](ssh_config.5.md), each ssh does what is right by itself, and with ControlPersist the connection stays in the background after the first session. The other ssh, or the master, can also be that of OpenSSH.

Whoever can use the socket can act as you on the server, without a login. Only you can connect to it. Put it in a folder that nobody else can write to, with %C in its name, so that each server and user has one of its own.

A master goes on until the last session that shares its connection has ended. In a shared session, \~. ends that session alone, and \~C, \~v, \~V, \~&, and \~^Z do nothing.

A session lets programs on the server reach an agent only when its own command says so, with `-A` or ForwardAgent, and the master has one. It is the agent of the master.

`-L`, `-R`, and `-D` of a shared session, and of `-O` forward, are the work of the master, and stay when the session ends. If the master cannot do one of those of a session, it ends the others that it began for that session. Then ssh makes a connection of its own and tries all of them there, and ExitOnForwardFailure decides what a second failure means.

`-O` forward makes no connection. When the master cannot do one of its forwardings, ssh ends with status 255. It still makes all the others, and they stay.

An ssh that ControlPersist, or `-f` with `-N`, keeps in the background writes no more to the standard error, except with `-v`. A program that reads the standard error of ssh `-v` to its end then waits for the end of that ssh too. `-E` avoids that.

### Forwarding

`-L`, `-R`, and `-D` let programs reach places through the connection. A FORWARD names where to listen, and then the place to connect to:

```
    [ADDRESS:]PORT:HOST:HOSTPORT
    [ADDRESS:]PORT:SOCKET
    SOCKET:HOST:HOSTPORT
    SOCKET:SOCKET
```

A SOCKET is the path of a Unix socket. An IPv6 address needs \[ and ] around it. Without ADDRESS, only programs on the same computer can connect. An empty ADDRESS or \* lets everyone connect.

### Tunnels

`-w` makes a network device here and another one on the server, and carries packets between them, so that whole networks can reach each other. It works between ssh and the sshd of OpenSSH, FreeBSD, and others too. The server needs PermitTunnel in [sshd\_config(5)](sshd_config.5.md). At both ends, making the device takes root, or a device that root has made for the user before, as with ip tuntap add dev tun3 mode tun user una on Linux and Breenix, or ifconfig tun3 create and chown una `/dev/tun3` on FreeBSD. On macOS only root can make one.

ssh and sshd give the devices no addresses. Do that with [ip(8)](ip.md) when they are there, as under EXAMPLES, or with [ifconfig(8)](ifconfig.md) on macOS and FreeBSD. The devices are gone when the connection ends, except those that were there before, and those of FreeBSD, which stay until ifconfig tun3 destroy. ssh stays until then, also when the command has ended.

Tunnel ethernet in [ssh\_config(5)](ssh_config.5.md) carries whole Ethernet frames, between devices with the names tap0, tap1, and so on, that a bridge can take in.

On macOS the device is utun0, utun1, and so on. The system has some of these for itself, and any takes the next free number. macOS has no device for Ethernet frames, so there ssh says so with Tunnel ethernet. On FreeBSD, any takes the first free number from 100 down.

## Options

- **`-4`**, **`-6`**\
  Use addresses of IPv4, or of IPv6, only.

- **`-A`**\
  Let programs on the server use your agent. Someone with root there can then log in with your keys elsewhere while you are connected. `-J` is safer when the server is only on the way.

- **`-a`**\
  Do not.

- **`-B INTERFACE`**\
  Connect from an address of this network interface.

- **`-b ADDRESS`**\
  Connect from this address.

- **`-C`**\
  Compress what goes both ways. This helps on slow lines only.

- **`-c CIPHERS`**\
  The ciphers to offer, with commas between them. Ciphers in [ssh\_config(5)](ssh_config.5.md) says how to change the usual list.

- **`-D [ADDRESS:]PORT`**\
  Listen here for programs that speak SOCKS, version 4 or 5, and connect from the server to where they ask.

- **`-E FILE`**\
  Write messages to the end of FILE and not to standard error.

- **`-e KEY`**\
  The key that starts an escape: a character, ^ and a letter for a control key, or none.

- **`-F FILE`**\
  Read FILE in place of `~/.ssh/config` and `/etc/ssh/ssh_config`. none reads no file.

- **`-f`**\
  Go to the background once you are logged in and `-L` and `-D` listen. ssh waits for the server's answer about `-R` too with `-N`, and when ExitOnForwardFailure is yes. `-f` means `-n` too, and needs a command or `-N`.

- **`-G`**\
  Show the settings that count for HOST, and do not connect.

- **`-g`**\
  Let other computers use the ports of `-L` and `-D`.

- **`-I READER`**\
  Log in with a key of the smart card for identities (PIV) in this reader, or internal for the one that is there. It is PKCS11Provider in [ssh\_config(5)](ssh_config.5.md).

- **`-i FILE`**\
  Log in with the key in FILE. The file can also be a public key whose private one the agent has. It can be repeated.

- **`-J HOST[,HOST...]`**\
  Connect to HOST first, and from there to the server. Each is \[USER@]HOST\[:PORT] or an ssh:// address. An ssh of its own makes each step, so your keys stay here. When ProxyJump in [ssh\_config(5)](ssh_config.5.md) names the server itself, only the hosts before it are in between. Of the options, only `-F` and `-v` count for these hosts too. Name the others in [ssh\_config(5)](ssh_config.5.md).

- **`-K`**\
  Log in with a ticket of Kerberos, and give the server one that it can use as you. This is GSSAPIAuthentication yes and GSSAPIDelegateCredentials yes. See KERBEROS.

- **`-k`**\
  Give no tickets of Kerberos to the server, whatever the settings say.

- **`-L FORWARD`**\
  Listen here, and connect from the server.

- **`-l USER`**\
  Log in as USER.

- **`-M`**\
  Let others share this connection, by the socket of `-S` or ControlPath. With `-MM`, the program of `SSH_ASKPASS` asks you about each session, each forwarding, and `-O` stop and exit. Without DISPLAY and without force in `SSH_ASKPASS_REQUIRE`, the answer is no. As in the original, `-O` cancel ends a forwarding without a question.

- **`-m MACS`**\
  The message authentication codes to offer, with commas between them.

- **`-N`**\
  Run no command. This is for `-L`, `-R`, and `-D`.

- **`-n`**\
  Read nothing from the standard input. ssh in the background needs it. `-W` reads it all the same.

- **`-O REQUEST`**\
  Ask something of the master at the socket, and end:

  - **`check`**\
    Is it there? ssh shows its process ID.

  - **`forward`**\
    Forward what `-L`, `-R`, and `-D` say from now on. The port that a server picks for `-R` goes to the standard output.

  - **`cancel`**\
    End the forwardings that `-L`, `-R`, and `-D` say. Connections that they have already made go on.

  - **`stop`**\
    Let no more sessions share the connection, and end after the last one.

  - **`exit`**\
    End the connection and all of its sessions.

- **`-o KEYWORD=VALUE`**\
  Set what a line of the configuration file sets. It counts before the files.

- **`-P TAG`**\
  A name that Match tagged in the configuration file looks for.

- **`-p PORT`**\
  The port of the server. It is 22 otherwise.

- **`-Q KIND`**\
  List what this ssh has of a kind: cipher, cipher-auth, compression, kex, key, key-cert, key-plain, key-sig, mac, protocol-version, or sig. A keyword such as Ciphers is a KIND too, and help lists them all.

- **`-q`**\
  Show neither warnings nor most errors.

- **`-R FORWARD`**\
  Listen on the server, and connect from here. With port 0 the server picks one, and ssh shows it. With \[ADDRESS:]PORT alone, programs there can connect to any place with SOCKS.

- **`-S PATH`**\
  The socket of a shared connection, like ControlPath. none shares nothing.

- **`-s`**\
  COMMAND is the name of a subsystem of the server, such as sftp.

- **`-T`**\
  Ask for no terminal.

- **`-t`**\
  Ask for a terminal for a COMMAND too. With `-tt`, also when the standard input is none. Then the far terminal keeps its usual modes, or, over a shared connection, has all of them off, as with the original: no echo, and no carriage returns.

- **`-V`**, **`--version`**\
  Show the version. As in the original, `-V` writes it to standard error.

- **`-v`**\
  Show what ssh does on the standard error. `-vv` also shows what both sides offer when they agree on ciphers and keys, and `-vvv` the number of each packet of the protocol. They are the levels DEBUG, DEBUG2, and DEBUG3 of LogLevel.

- **`-W HOST:PORT`**\
  Connect the standard input and output with HOST from the server, and run no command.

- **`-w LOCAL[:REMOTE]`**\
  Make a tunnel between the device tunLOCAL here and tunREMOTE on the server. Each is a number, or any for the next free one, which counts for REMOTE when it is missing. It is TunnelDevice and Tunnel point-to-point in one, but Tunnel ethernet before it stays.

- **`-X`**, **`-Y`**\
  Let programs with windows, which run on the server, use your display (X11 forwarding). The server puts a display of its own into DISPLAY for them. It needs X11Forwarding yes in [sshd\_config(5)](sshd_config.5.md) and xauth(1) there, and here DISPLAY and xauth(1). When the server says no, ssh says so and goes on without.

  `Someone with root on the server can use your display too` while you are connected, and so can read what you type into any window. For servers that you do not trust, use `-X` with ForwardX11Trusted no: the display then treats the programs as untrusted, and keeps them away from your other windows. That is not the default, as with Debian's ssh, because some programs end with an error then. With `-Y` programs are trusted, whatever ForwardX11Trusted says.

  The key to your display, its cookie, never leaves this computer. The server gets one that is made up for the connection, and ssh puts the real one in its place.

- **`-x`**\
  Forward no windows of X.

- **`-y`**\
  Send messages to the log of the system, which journalctl or `/var/log` shows, and not to the terminal. SyslogFacility in [ssh\_config(5)](ssh_config.5.md) says where in it they go. What ssh says about its options, and all questions, stay on the terminal. `-E` is an error with it.

- **`--help`**\
  Show a summary of the options.

## Keys with a passphrase

ssh asks for the passphrase of a key only when the server accepts that key, and up to NumberOfPasswordPrompts times. BatchMode never asks. Then the next key has its turn.

A key that begins with BEGIN OPENSSH PRIVATE KEY, as [ssh-keygen(1)](ssh-keygen.md) writes it, needs one more program: bcrypt-pbkdf, from `https://github.com/ryanbreen/bcrypt-pbkdf`. It makes the secret that opens the key out of the passphrase. ssh looks for it in the folders of PATH. It passes over a folder that is not named from / on, and a program that someone other than you and root owns or can replace. When there is none, ssh says so and goes on with the next key. Keys without a passphrase, keys in PEM and PKCS#8 with one, the agent, and passwords do not need it.

## Kerberos

After kinit(1), ssh can log in with your tickets, and no password or key is needed. The server and its realm have to know each other, and [sshd\_config(5)](sshd_config.5.md) says what the server needs. Two ways lead there, and both are off otherwise:

- GSSAPIAuthentication yes, or `-K`, logs in with a ticket for the host once the connection is there. The key of the host is checked as always.
- GSSAPIKeyExchange yes has the ticket prove who the server is, so that its key does not have to be known. Then the ticket logs you in too.

The ticket is for host/NAME, with the name of the server in small letters and without a dot at the end. ssh keeps in mind where the name is from. It is a given one when you typed it, or when HostName or GSSAPIServerIdentity in [ssh\_config(5)](ssh_config.5.md) has it, also with a domain from CanonicalDomains or from `qualify_shortname` in krb5.conf. It is a found one when the network had a part in it: an answer of DNS, or a search domain of `/etc/resolv.conf`, which a name without a dot gets when `qualify_shortname` is not set.

- In an exchange, a ticket takes the place of the key only for a given name, whatever GSSAPITrustDns says. Otherwise ssh checks the key of the host as always.
- A login can use a found name too, but only at a server that is proven, by its key or by such an exchange. Found names are a name that CanonicalizePermittedCNAMEs allows, a short name with a search domain, and, with GSSAPITrustDns yes, what DNS calls the address of the server. When the name is an alias in DNS or `/etc/hosts`, ssh asks for a ticket under the name itself, and if the realm has none, under the one that the alias leads to, unless `dns_canonicalize_hostname` in krb5.conf is false. When HostName is an address, ssh tries HostKeyAlias, if that is a name, then what the address is called, unless rdns or `dns_canonicalize_hostname` in krb5.conf is false, and then the address.

The first name that the realm has a ticket for is the only one that the server sees. When the server goes by another name, such as the one that DNS has for its address, GSSAPIServerIdentity gives that one. GSSAPIClientIdentity picks one of several users of yours.

With `-K` or GSSAPIDelegateCredentials yes, the server also gets a ticket that it can use as you. `Someone with root there can then act as you` until it ends, so do that only for servers that you trust. Only a server that is proven gets one. A key that ssh took without a look is no proof: that is a new key with StrictHostKeyChecking no or accept-new, a wrong or revoked one with no, and any with NoHostAuthenticationForLocalhost. There a login needs a given name, and hands on no ticket.

The tickets are where KRB5CCNAME or `default_ccache_name` in `/etc/krb5.conf` says, or in `/tmp/krb5cc_UID`. [curl(1)](curl.md) names the settings of krb5.conf that count, under KERBEROS. When there is no ticket, `-v` says why, and the next way to log in has its turn.

## Exit status

The status of the command. 255 after an error of ssh, and when a signal ended the command: ssh then shows which one it was.

## Environment

- **`SSH_AUTH_SOCK`**\
  The socket of the agent.

- **`SSH_ASKPASS`**, **`SSH_ASKPASS_REQUIRE`**\
  A program that asks for passwords, which is `/usr/bin/ssh-askpass` otherwise, and when it does: never, prefer, or force. Without the second one, it asks when there is no terminal and DISPLAY or `WAYLAND_DISPLAY` has a value.

- **`TERM`**\
  The type of the terminal. The server gets it.

- **`SHELL`**\
  The shell that runs ProxyCommand, LocalCommand, and Match exec.

- **`PATH`**\
  The folders where ssh looks for bcrypt-pbkdf. See Keys with a passphrase.

- **`KRB5CCNAME`**, **`KRB5_CONFIG`**\
  Your tickets, and the settings of Kerberos. See KERBEROS.

- **`DISPLAY`**, **`XAUTHORITY`**\
  Your display, for `-X` and `-Y`, and the file where xauth(1) finds its cookie, which is `~/.Xauthority` otherwise.

## Files

- **`~/.ssh/config`**, **`/etc/ssh/ssh_config`**\
  The settings, as [ssh\_config(5)](ssh_config.5.md) describes them.

- **`~/.ssh/known_hosts`**, **`/etc/ssh/ssh_known_hosts`**\
  The keys of servers.

- **`~/.ssh/id_rsa`**, **`~/.ssh/id_ecdsa`**, **`~/.ssh/id_ecdsa_sk`**, **`~/.ssh/id_ed25519`**, **`~/.ssh/id_ed25519_sk`**\
  Your keys. The public one of each has `.pub` at the end of its name.

## Limits

`-O` proxy is missing, and ends ssh with an error that says so.

These are missing too:

- Readers of smart cards on Breenix. There ssh says that it has no way to them.
- Tunnels of Ethernet frames on macOS, which has no device for them.
- Security keys that know only U2F, which came before FIDO2, and those over NFC and Bluetooth.
- The keywords that [ssh\_config(5)](ssh_config.5.md) names under [Limits](#limits).

It differs from the original here:

- A key in OpenSSH's format whose passphrase counts for more than 10000 rounds (ssh-keygen `-a`) is refused. The usual number is 24.
- SecurityKeyProvider names a device or a socket, and `-I` and PKCS11Provider a reader or a socket, and not a library, which would run in ssh and see what it sees. So a card has to be one for PIV (NIST SP 800-73).
- A tunnel is made only on a connection to a host whose key is known, and `-w` on a shared connection says that it has no effect.
- With ControlMaster auto, the original deletes a file that is where the socket should be, whatever it is. ssh deletes only a socket at which nobody listens.
- A session on a shared connection gets the variables of SendEnv and SetEnv, which it lacks with the original.
- A forwarding on a shared connection gets no more than the command that asks for it and the master both allow, by PermitRemoteOpen, GatewayPorts, StreamLocalBindMask, and StreamLocalBindUnlink. With the original, only what the master allows counts.
- When the master cannot do all that a session wants, and ssh makes a connection of its own, the master ends the forwardings that it had begun for that session. The original leaves them there, and those with a fixed port are in the way of the same ones on the new connection.
- `-O` forward with several forwardings prints the port that the server picked for `-R` 0 even when another of them failed. The original then keeps it to itself.
- A master that went on although the host had another key than the known one (StrictHostKeyChecking no) gives a session only to a command that says no too. Others make connections of their own, which check the host. The original gives a session to each.
- With ControlPersist, and with `-f` and `-N`, ssh waits for the answers to `-R` before it goes to the background, so that you see which port the server picked, or that it refused. The original does that only with ExitOnForwardFailure yes.
- `-v`, `-vv`, and `-vvv` show fewer lines than those of the original, though in its words where both do the same, and \~# fewer facts about each connection.
- When a program on the server has closed its half of a connection to your display, ssh still hands on what the display answers. The original closes the connection at once, and that answer is lost. ssh in turn stays until the display closes the connection too.
- With ForwardX11Trusted no, each session that shares a connection has all the time of ForwardX11Timeout for its programs. The original gives all of them the time of the first, and one that begins later opens no window. ForwardX11Timeout 0 is without an end, where with the original the first window has to come within a minute.
- An ssh:// address can have an IPv6 address in brackets, which the original refuses.
- When a host has several addresses, ssh tries the next one a quarter of a second after one that does not answer, and ConnectTimeout counts once for all of them. The original waits for the end of the first attempt, and its ConnectTimeout counts for each address.
- When the standard input cannot be read to its end, ssh says so and ends with status 255. The original sends what it has, as if that were all, and the command on the server can take a part of a file for the whole.
- A name of a user with a \$ is an error. In a ProxyCommand, a LocalCommand, or a Match exec with %r, your shell would expand it, and someone who gives you an address could add options with it.
- A ProxyJump for all hosts leaves out the host that ssh connects to. When hosts lead back to each other by ProxyJump or ProxyCommand, ssh ends with an error after 32 of them. The original starts more programs without an end in both cases.
- When a server wants a new password, the end of the input (ctrl-D) in place of that password ends the request. The original then sends an empty one, although it says that this is how to quit.
- A program that reads nothing for 10 minutes from a forwarded connection that the server has closed loses the rest. The original waits without an end.

### Two programs and one known\_hosts

Each ssh of Wonderland waits for the others before it changes the file, if the file system has locks. Some do not, such as some network file systems. There, no ssh waits. Other programs, such as the ssh of OpenSSH, never wait. When one that does not wait changes the file at the same moment, this can happen:

- Both add a host. Both lines are there, because ssh adds its line in one write at the end of the file. When both add the same host, it is there twice, which does no harm.
- UpdateHostKeys takes out a key that the server has no more. For that, ssh writes a new file and puts it in the place of the old one. If the old one has changed by then, ssh leaves it as it is. A line that comes in the instant after this last look is lost, and the other program asks about its host again.
- The other program writes a new file, as `ssh-keygen -R` of OpenSSH does. A line that ssh adds in the meantime can be lost, and ssh asks about the host again.

## Related

[curl(1)](curl.md), [ftp(1)](ftp.md), [ssh-add(1)](ssh-add.md), [ssh-agent(1)](ssh-agent.md), [ssh-copy-id(1)](ssh-copy-id.md), [ssh-keygen(1)](ssh-keygen.md), [ssh-keyscan(1)](ssh-keyscan.md), [telnet(1)](telnet.md), xauth(1), [ssh\_config(5)](ssh_config.5.md), [sshd(8)](sshd.md)

[Manual page](../../userland/man/pages/man1/ssh.1) · [All commands](README.md)
