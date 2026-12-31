<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/socat.1. Do not edit it by hand. -->

# socat

Relay bytes between two addresses.

Compared with **socat 1.8.0.3**, the version in Debian 13, in all of its [36 test cases](../../userland/socat/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Addresses](#addresses) · [Address options](#address-options) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Pass each connection to this port on to a server.

```sh
socat TCP-LISTEN:8080,fork,reuseaddr TCP:server:80
```

Run a program for each connection to a Unix socket.

```sh
socat UNIX-LISTEN:control,fork EXEC:./handler
```

Save the standard input to a file.

```sh
socat -u STDIN OPEN:record,creat,trunc
```

Serve a program with TLS, and talk to it.

```sh
socat OPENSSL-LISTEN:4433,fork,cert=server.pem,verify=0 EXEC:./handler
socat - OPENSSL:server:4433,cafile=authority.pem
```

Type lines for a server, with a history, and keep passwords out of it.

```sh
socat READLINE,history=.lines,noecho='[Pp]assword:' TCP:server:23
```

Make a terminal that talks to a Unix socket.

```sh
socat PTY,link=terminal,rawer UNIX-CONNECT:control
```

## Usage

```
socat [options] address address
```

Open the first address, then the second, and pass on what arrives at either to the other. An address is a file, a socket, a listener, a program, or a terminal. At the end of input of one side, the writing half of the other is shut down, so that a peer can still answer.

## Options

- **`-u`**, **`-U`**\
  Copy only from the first address to the second, or only back.

- **`-b bytes`**\
  Read at most this much at once. The default is 8192.

- **`-t seconds`**\
  After one side has ended, wait this long for the other one. The default is half a second, and each transfer starts it again.

- **`-T seconds`**\
  End after this long without a transfer. Both times may have a fraction. Data that still waits for a reader that has stopped is then lost, although the exit status is 0.

- **`-4`**, **`-6`**, **`-0`**\
  Prefer IPv4 (the default), IPv6, or neither.

- **`-v`**, **`-x`**\
  Write what passes to standard error, as text or in hexadecimal. The marks > and \< give the direction.

- **`-r file`**, **`-R file`**\
  Append what goes to the second address, or to the first, to a file.

- **`-d`**, **`-d0 to -d4`**\
  Report more. By default errors and warnings show; `-d0` hides warnings.

- **`-D`**, **`--statistics`**\
  List the open descriptors before the transfer, or report the blocks and bytes of each direction after it. USR1 also reports them, at any time.

- **`-ls`**, **`-lf file`**, **`-ly[facility]`**, **`-lm[facility]`**\
  Report to standard error, a file, the system log, or standard error until the transfer starts and the system log from then on.

- **`-lp name`**, **`-lu`**, **`-lh`**\
  Set the name in reports and in the names of variables, add microseconds, or add the host name.

- **`-L file`**, **`-W file`**\
  Take a lock file, or fail, or wait for it. It is removed at the end.

- **`-h`**, **`-hh`**, **`-V`**\
  Show the options and addresses, the address options too, or the version.

## Addresses

An address is a name, arguments after colons, and options after commas. Names and options ignore case. Quotes, a backslash, and brackets protect commas and colons. Two addresses joined by !! are read and written.

- **`-`**, **`STDIO`**, **`STDIN`**, **`STDOUT`**, **`STDERR`**, **`FD:number`**\
  Standard input and output, or a descriptor that is open already. A number alone is one too.

- **`OPEN:file`**, **`CREATE:file`**, **`GOPEN:file`**\
  Open a file, make or empty one, or do what suits the entry: append to a file, or connect to a socket. A word with a slash means GOPEN.

- **`PIPE`**, **`PIPE:file`**, **`SOCKETPAIR`**\
  What is written comes back. With a name, use or make a named pipe.

- **`EXEC:command`**, **`SYSTEM:command`**, **`SHELL:command`**\
  Run a program, a command of sh(1), or a command of the shell that SHELL names. Options: `pty`, `pipes`, `stderr`, `fdin`, `fdout`, `nofork`, `path`, `login`, `setsid`, `setpgid`, and `ctty`. A program that still runs when socat ends gets a TERM signal. One that only takes data, as with `-u` or after !!, has one second for its work after the end of the data, whatever `-t` says. If it still has work after a first signal, it gets another when socat ends. When it ends before the data does, the transfer ends too, once no data has moved for the time of `-t`. The command of SYSTEM does not get the signal, and goes on.

  With `nofork` a program takes the place of socat, and the program of the other address goes on without it, unless this one cannot start.

- **`READLINE`**\
  Standard input and output, as lines that someone types at a terminal, with the editing, the history, and the init file of readline(3). The last line of the output, when it has no end yet, is the prompt. What comes while a line is typed shows after it. Options: `history=file` to read the history from a file, which only its owner can read when it is new, and add each line there, `prompt=text` for a prompt of its own, `noprompt` for none, and `noecho=pattern` for lines that neither the screen nor the history shall have: those whose prompt matches this extended regular expression (regex(7)). With it, what comes while a line is typed shows at once, above the line, and four rules hold. After a prompt that matches, the line is not shown, and is not in the history. If such a prompt comes while a line is typed, that line is taken as the secret, and leaves the screen, unless the terminal has no way to erase. After any other prompt, the line is shown, and is in the history. Without a prompt, the line is shown, but is not in the history. A line that was typed or pasted ahead is sent as it is, but is not shown, and is not in the history, as nobody knows what it answers. That is a line whose first key came before the other side had said anything, or no later than a twentieth of a second after the line before it. If the other side echoes what it gets, its echo still shows.

- **`PTY`**\
  Make a pseudo-terminal. Options: `link=file` for a symbolic link to it, `wait-slave`, `pty-interval`, `mode`, `raw`, `rawer`, and `echo=0`.

- **`TCP:host:port`**, **`TCP-LISTEN:port`**\
  Connect, or accept a client. TCP4 and TCP6 choose the version. The same two forms, and the four of datagrams below, exist for UDP. A port can also be the name of a service in services(5).

- **`UDP-SENDTO`**, **`UDP-RECVFROM`**, **`UDP-RECV`**, **`UDP-DATAGRAM`**\
  Exchange packets with one address, answer the sender of one packet, only receive, or use a broadcast or multicast address.

- **`SCTP:host:port`**, **`SCTP-LISTEN`**, **`DCCP`**, **`DCCP-LISTEN`**, **`UDPLITE`**\
  The same with another protocol, where the system has it: the forms of TCP for SCTP and DCCP, and those of UDP for UDPLITE. SCTP cannot end one direction alone, so an answer to the end of the data needs `shut-none`. A service without a port of SCTP has the one of TCP, and one without a port of UDPLITE the one of UDP.

- **`OPENSSL:host:port`**, **`OPENSSL-LISTEN:port`**\
  Connect or accept with TLS, version 1.2 or 1.3. A client checks the certificate of the server and its name, and a server the certificate of the client, against `cafile` or `capath`. `verify=0` takes any, or none. A listener needs a `cert`.

- **`OPENSSL-DTLS-CLIENT:host:port`**, **`OPENSSL-DTLS-SERVER:port`**\
  The same over UDP, with DTLS 1.2, and with the same options. Packets that get lost while the two sides greet each other are sent again; what gets lost later is gone, as with UDP. A listener first asks a client to prove its address, and keeps nothing for one that does not. The greeting may take 60 seconds, or the time of `rcvtimeo`, where 0 is no limit. The end of the data is said three times, unless the other side answers. A listener whose client has said nothing after the greeting stays until two minutes after the greeting, since the client may still ask for its last packet. Nothing that the client sends makes that longer.

- **`IP-SENDTO:host:protocol`**, **`IP-DATAGRAM`**, **`IP-RECVFROM:protocol`**, **`IP-RECV`**\
  Exchange raw IP packets of the protocol with this number, as with UDP. IP4 and IP6 choose the version. A packet arrives without its header, and is sent without one unless the number is 255. This needs the rights of root.

- **`INTERFACE:name`**\
  Exchange whole frames of a network interface, with the headers of its link. Frames that this machine sends do not show. With `type=2` they come and go without the header, and `retrieve-vlan` puts the tag of a VLAN back into a frame. `promisc` and `allmulti` hold until socat ends, and `promisc=0` leaves the interface as it is. The other flags of netdevice(7), such as `up` or `up=0`, are set for good, and need the right to do so.

- **`TUN`**, **`TUN:address/bits`**\
  Make a network interface whose packets are the data of this address. Options: `iff-up`, without which it carries nothing, `tun-name`, `tun-type=tap` for whole frames, `iff-no-pi`, `tun-device`, and the flags of netdevice(7), such as `iff-promisc`.

- **`SOCKET-CONNECT:domain:protocol:address`**, **`SOCKET-LISTEN`**\
  Use a stream socket of any family, by its numbers. The address is what comes after the family in the address of bind(2), as data (below).

- **`SOCKET-SENDTO:domain:type:protocol:address`**, **`SOCKET-DATAGRAM`**, **`SOCKET-RECV`**, **`SOCKET-RECVFROM`**\
  Use a socket for packets of any family in the same way.

- **`VSOCK-CONNECT:cid:port`**, **`VSOCK-LISTEN:port`**\
  Connect a virtual machine and its host.

- **`POSIXMQ:/name`**, **`POSIXMQ-READ`**, **`POSIXMQ-RECV`**, **`POSIXMQ-SEND`**\
  Exchange messages with a queue of mq\_overview(7), which is made when it is not there: both ways, only read, take one message, or only send. A block is a message, and an empty message is the end. A block has to have room for the longest message of the queue (see `-b`); with a smaller one, socat fails, and the message stays in the queue. When `readbytes` ends inside of a message, the rest of that message is lost, and a warning says so. What goes into a full queue waits for room, and so does the empty message that `shut-null` sends at the end. When the reader of the queue is gone, socat therefore waits without an end, unless `-T` says for how long. With `fork`, POSIXMQ-RECV starts a process for each message. Options: `mq-prio=n` for the priority of what is sent, `mq-flush` to drop what the queue has, `mq-maxmsg=n` and `mq-msgsize=n` for the limits of a new queue, `creat=0`, `excl`, `nonblock` to end when POSIXMQ-RECV finds no message, `mode`, `user`, `group`, `unlink-early`, and `unlink-close`. Linux and Breenix have such queues.

- **`ACCEPT-FD:number`**\
  Accept a client of a socket that is open already and listens.

- **`UNIX-CONNECT:file`**, **`UNIX-LISTEN`**, **`UNIX-CLIENT`**\
  Use a local socket. UNIX-SENDTO, UNIX-RECVFROM, and UNIX-RECV are those of packets. The same names with ABSTRACT use Linux names without a file.

- **`SOCKS4:server:host:port`**, **`SOCKS4A`**, **`SOCKS5-CONNECT`**, **`PROXY`**\
  Connect through a SOCKS server or an HTTP proxy. Options: `socksport`, `socksuser`, `proxyport`, `proxy-auth`, and `resolve`.

- **`SOCKS5-LISTEN:server:host:port`**\
  Have a SOCKS server listen at this address, and take the first connection that comes there, from whomever the server lets in. The port of the server is `socksport`, or a word of its own after the server, as with SOCKS5-CONNECT. With `fork`, socat asks the server again after each connection.

## Address options

- **`fork`**, **`max-children=n`**\
  Serve each client in a process of its own, at most *n* at once. An address that connects makes one connection after each interval.

- **`retry=n`**, **`forever`**, **`interval=seconds`**\
  Try again after a failure.

- **`bind=address`**, **`sourceport=port`**, **`range=network/bits`**, **`lowport`**\
  Set the local address or port, or turn other clients away.

- **`reuseaddr`**, **`backlog=n`**, **`accept-timeout=seconds`**, **`connect-timeout=seconds`**\
  Control a listener or a connection. A TCP listener has reuseaddr on unless it is given as `reuseaddr=0`. The time to connect does not include the answer of a proxy, which has no limit.

- **`crnl`**, **`cr`**\
  Turn line feeds into CR LF or CR when writing, and back when reading.

- **`readbytes=n`**, **`escape=code`**, **`ignoreeof`**, **`null-eof`**\
  End after *n* bytes or at a byte, wait for more at the end of a file, or take an empty packet as the end.

- **`shut-none`**, **`shut-down`**, **`shut-close`**, **`shut-null`**\
  Choose what happens to this side when the other one has ended.

- **`creat`**, **`excl`**, **`trunc`**, **`append`**, **`seek=n`**, **`ftruncate=n`**\
  Control how a file opens.

- **`mode`**, **`user`**, **`group`**, **`umask`**, **`unlink-early`**, **`unlink-close`**, **`lockfile`**\
  Set the mode and owner of what is made, or when it is removed.

- **`su=user`**, **`setuid`**, **`setgid`**, **`chroot`**, **`chdir`**\
  Change what the process may do after opening the address. A *user* of digits alone is a user ID. The accounts and groups are those outside of the new root.

- **`cafile=file`**, **`capath=directory`**, **`cert=file`**, **`key=file`**\
  Name the authorities to trust, and the certificate and the key of this side for TLS. The key can be in the file of the certificate.

- **`verify`**, **`commonname=name`**, **`snihost=name`**, **`no-sni`**\
  Choose whether TLS checks the other side, which name it must have, and which one the greeting asks for.

- **`min-version`**, **`max-version`**, **`cipher=list`**, **`maxfraglen=n`**, **`maxsendfrag=n`**\
  Choose the versions and ciphers of TLS, and the length of its records.

- **`sctp-nodelay`**, **`sctp-maxseg=n`**, **`ccid=n`**, **`udplite-send-cscov=n`**, **`udplite-recv-cscov=n`**\
  Set options of SCTP, DCCP, and UDP-Lite.

- **`type=n`**, **`protocol=n`**, **`setsockopt=level:option:data`**\
  Choose the type or the protocol of a socket, or set one of its options by number. setsockopt-int takes an integer, setsockopt-string a text, setsockopt-listen is for a socket that listens, and setsockopt-connected for a connection.

`-hh` lists every option, with its other names.

### Data

Some addresses and options are bytes, written as a letter for the type and its value: x and pairs of hexadecimal digits; i, s, l, and b for a decimal integer of the size of a C int, short, long, or char, and the same in capitals without a sign; or characters in quotes. White space can part more values of the same type.

## Environment

A program run by EXEC, SYSTEM, or SHELL gets `SOCAT_PEERADDR`, `SOCAT_PEERPORT`, `SOCAT_SOCKADDR`, `SOCAT_SOCKPORT`, `SOCAT_PID`, `SOCAT_PPID`, and `SOCAT_VERSION`. The last one names the version compared with, 1.8.0.3.

With TLS it also gets `SOCAT_OPENSSL_CIPHER`, `SOCAT_OPENSSL_PROTO_VERSION`, and, when the other side has a certificate, `SOCAT_OPENSSL_X509_SUBJECT`, `SOCAT_OPENSSL_X509_ISSUER`, and one variable for each part of the subject, such as `SOCAT_OPENSSL_X509_COMMONNAME`.

## Exit status

0 after a transfer, 1 after an error, and 128 plus its number after a signal. A program that fails gives 1, or its own status with nofork.

## Notes

`-g`, `-s`, a mask after `-S`, bind with UNIX-CONNECT, and the options for file locks, TCP wrappers, network namespaces, name servers, and other terminal settings are not supported. They are refused, never ignored. INTERFACE, TUN, and VSOCK are for Linux.

TLS and DTLS have no versions before 1.2, and no ciphers without encryption or without a certificate. A certificate that has a list of names is not also known by its common name. When the other side closes the connection before it ends TLS, which someone in between can also do, what came is handed on, and the status is 1 with a message. A peer behind TLS then gets no clean end from socat, and neither does it after any other error of the source.

The value of a socket option that is set by number has at most four bytes, but for the few whose longer value is known to be plain data. A number in data has to fit into its type, the number of an option into 32 bits, unless it counts bytes, and a tun-name into 15 characters.

With `pipes`, a program sees the end of its input at once. The reference leaves the pipe open until `-t` runs out. SIGPIPE keeps its usual action in a program, which the reference leaves ignored.

An address that has to be read fails before it opens if it can only be written, as with CREATE, so the file stays as it is. PIPE does not write to a file that is not a named pipe, and trunc does not empty a file that is only read. When a program that only takes data fails, or the shell of SHELL is missing, so does this socat.

Without a terminal, READLINE passes its lines on as STDIO does, and there is no history. Blank lines are not in it.

mq-prio is only for what is sent: a queue tells the priority of a message once nobody else can get it any more.

IPv6 listeners also take IPv4 clients where the system is set up so. The option ipv6only turns them away.

## Related

[nc(1)](nc.md), [stty(1)](stty.md)

[Manual page](../../userland/man/pages/man1/socat.1) · [All commands](README.md)
