<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/socat.1. Do not edit it by hand. -->

# socat

Relay bytes between two addresses.

Compared with **socat 1.8.0.3**, the version in Debian 13, in all of its [36 test cases](../../userland/socat/suite).

> [!NOTE]
> **What's missing:** TLS, SCTP, raw IP, and network interfaces.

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

- **`PTY`**\
  Make a pseudo-terminal. Options: `link=file` for a symbolic link to it, `wait-slave`, `pty-interval`, `mode`, `raw`, `rawer`, and `echo=0`.

- **`TCP:host:port`**, **`TCP-LISTEN:port`**\
  Connect, or accept a client. TCP4 and TCP6 choose the version. The same two forms, and the four of datagrams below, exist for UDP.

- **`UDP-SENDTO`**, **`UDP-RECVFROM`**, **`UDP-RECV`**, **`UDP-DATAGRAM`**\
  Exchange packets with one address, answer the sender of one packet, only receive, or use a broadcast or multicast address.

- **`UNIX-CONNECT:file`**, **`UNIX-LISTEN`**, **`UNIX-CLIENT`**\
  Use a local socket. UNIX-SENDTO, UNIX-RECVFROM, and UNIX-RECV are those of packets. The same names with ABSTRACT use Linux names without a file.

- **`SOCKS4:server:host:port`**, **`SOCKS4A`**, **`SOCKS5-CONNECT`**, **`PROXY`**\
  Connect through a SOCKS server or an HTTP proxy. Options: `socksport`, `socksuser`, `proxyport`, `proxy-auth`, and `resolve`.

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

`-hh` lists every option, with its other names.

## Environment

A program run by EXEC, SYSTEM, or SHELL gets `SOCAT_PEERADDR`, `SOCAT_PEERPORT`, `SOCAT_SOCKADDR`, `SOCAT_SOCKPORT`, `SOCAT_PID`, `SOCAT_PPID`, and `SOCAT_VERSION`. The last one names the version compared with, 1.8.0.3.

## Exit status

0 after a transfer, 1 after an error, and 128 plus its number after a signal. A program that fails gives 1, or its own status with nofork.

## Notes

TLS, SCTP, DCCP, UDP-Lite, raw IP, SOCKET-, TUN, INTERFACE, VSOCK, POSIXMQ, READLINE, and a SOCKS5 listener are not supported. Neither are `-g`, `-s`, a mask after `-S`, bind with UNIX-CONNECT, and the options for file locks, TCP wrappers, network namespaces, name servers, and other terminal settings. They are refused, never ignored.

With `pipes`, a program sees the end of its input at once. The reference leaves the pipe open until `-t` runs out. SIGPIPE keeps its usual action in a program, which the reference leaves ignored.

Where the reference can lose data, this socat does not follow it. An address that has to be read fails before it opens if it can only be written, as with CREATE; the reference empties the file first. PIPE does not write to a file that is not a named pipe, and trunc does not empty a file that is only read. When a program that only takes data fails, or the shell of SHELL is missing, so does this socat; the reference exits with 0.

IPv6 listeners also take IPv4 clients where the system is set up so. The option ipv6only turns them away.

## Related

[nc(1)](nc.md), [stty(1)](stty.md)

[Manual page](../../userland/man/pages/man1/socat.1) · [All commands](README.md)
