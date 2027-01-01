<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nc.1. Do not edit it by hand. -->

# nc

Copy bytes over TCP, UDP, and Unix sockets.

Compared with **OpenBSD netcat 1.229**, the version in Debian 13, in all of its [38 test cases](../../userland/nc/suite).

## Examples

Wait for a connection, and save what arrives.

```sh
nc -l 8080 > file
```

Send a file to that port.

```sh
nc -N host 8080 < file
```

See which of these ports are open.

```sh
nc -zv host 20-30
```

Ask a web server for its first page.

```sh
printf 'GET / HTTP/1.0\n\n' | nc -C host 80
```

Connect through a proxy.

```sh
nc -x proxy:1080 host 22
```

## Usage

```
nc [options] host port...
nc -l [options] [address] port
nc -U [options] path
```

Send standard input to a peer and write what it answers to standard output. A client that has sent everything waits for the peer to end. A listener is done when its client is.

A port is a number, a service name, or a range such as 20-30. Each port of a list is used in turn.

## Options

- **`-4`**, **`-6`**\
  Use IPv4 only, or IPv6 only. A listener with `-6` turns IPv4 clients away.

- **`-b`**\
  Allow broadcast addresses.

- **`-C`**\
  Send CR LF for each line feed that has no CR yet.

- **`-D`**\
  Turn on debugging of the socket, which Linux allows only to root.

- **`-d`**\
  Do not read standard input.

- **`-F`**\
  Hand the connected socket on, and end without copying anything. It goes with one zero byte to standard output, which has to be a Unix socket. OpenSSH takes it so with its setting ProxyUseFdpass. With `-l` it changes nothing.

- **`-I size`**, **`-O size`**\
  Set the size of the receive or send buffer of the socket.

- **`-i seconds`**\
  Wait after each line sent, and between the ports of a list, but not with `-z`.

- **`-k`**\
  With `-l`, serve one client after another. Over UDP, take packets from everyone.

- **`-l`**\
  Listen. Give the address and port as operands, or with `-s` and `-p`. Port 0 lets the system choose, and `-v` shows its choice.

- **`-M ttl`**, **`-m ttl`**\
  Set the time to live or hop limit of packets, or the least one to take.

- **`-N`**\
  End the sending side at the end of standard input. Some servers answer only then.

- **`-n`**\
  Take numeric addresses only, and show no names.

- **`-P user`**\
  The user for an HTTP proxy that wants a login. The password is asked for on the terminal, up to three times, and only if the proxy wants it.

- **`-p port`**\
  Send from this port.

- **`-q seconds`**\
  As `-N`. Over UDP, which has no end, leave this long after the end of standard input. A negative number changes nothing.

- **`-r`**\
  Use the ports in a random order.

- **`-S`**\
  Sign each segment of TCP with MD5 (RFC 2385), and take only what the peer has signed with the same password. The terminal is asked for that password, of 1 to 80 bytes, before anything else. A listener takes it for every peer. The kernel has to know such signatures, as those of Linux and Breenix do. Where it does not, as on an older Breenix, `nc` says so and ends.

- **`-s address`**\
  Send from this address. With `-uU`, the path of the socket that receives the answers. Without it, that socket is in a private directory in `/tmp`, which goes away at the end.

- **`-T tos`**\
  Set the type of service: lowcost, lowdelay, reliability, throughput, critical, inetcontrol, netcontrol, ef, af11 to af43, cs0 to cs7, or a number.

- **`-t`**\
  Refuse the options that a TELNET server offers or asks for.

- **`-U`**\
  Use a Unix socket. On Linux, `@name` is one without a file.

- **`-u`**\
  Use UDP, or with `-U` a socket of packets.

- **`-v`**\
  Describe connections and failures on standard error.

- **`-W count`**\
  End after receiving this often.

- **`-w seconds`**\
  Give up a connection that takes longer, or is silent for longer. The answer of a proxy has no limit, and neither has the wait of a listener for its first client. A reader of standard output that stops for this long also ends the transfer: what it has not taken is lost, although the exit status is 0.

- **`-X 4|5|connect`**\
  Choose the protocol of the proxy: SOCKS version 4, SOCKS version 5 (the default), or HTTP CONNECT.

- **`-x proxy[:port]`**\
  Connect through this proxy. The port is 1080, or 3128 for HTTP. Put an IPv6 address in brackets.

- **`-Z`**\
  Use DCCP, on a system that has it.

- **`-z`**\
  Only check which ports are open. Over UDP this sends a byte each second, for three seconds or as long as `-w`, and calls a port open unless the peer says that it is closed.

## Exit status

0 if a connection was made, and 1 if none was or an error happened. An error is also a TCP or Unix connection that the peer resets, or that ends before the peer has taken all of the input. With `-zu` the last port decides.

## Notes

`-V` (routing tables) is refused, as on every Linux.

Over TCP, `-q` does not end a transfer that the peer keeps open, as in the reference, whose manual page says otherwise.

The reference exits with 0 when a peer resets the connection, or takes only part of the input. It also lets IPv4 clients in with `-6 -l`, and gives up when `-s` does not fit the first address of a host.

A listener with `-U` replaces a socket that is already there. The reference also removes any other file of that name, which stays here.

## Related

[socat(1)](socat.md), [ss(8)](ss.md)

[Manual page](../../userland/man/pages/man1/nc.1) · [All commands](README.md)
