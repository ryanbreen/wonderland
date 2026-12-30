<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ping6.1. Do not edit it by hand. -->

# ping6

Measure IPv6 echo delivery and delay.

Compared with **iputils 20240905**, the version in Debian 13, in all of its [36 test cases](../../userland/ping6/suite).

[Where it works](#where-it-works) says how the systems differ.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Access](#access) · [Exit status](#exit-status) · [Notes](#notes) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Ask this host three times for an answer.

```sh
ping6 -c 3 ::1
```

## Usage

```
ping6 [options] host
ping -6 [options] host
```

Send ICMPv6 echo requests to *host* until interrupted or the count is reached, and print each reply and the totals. ping6 and `ping -6` are one program.

*host* is a name or an IPv6 address. A link-local address needs the interface as well. Add a percent sign and its name to the address, as in `%eth0`, or use `-I`.

The interrupt signal prints the totals and stops. The quit signal prints the totals so far and goes on.

## Options

- **`-c`**, **`--count number`**\
  Stop after this many replies. With `-w`, wait for them until the deadline.

- **`-i`**, **`--interval seconds`**\
  Allow this many seconds between requests, with a fraction if needed. The default is 1.

- **`-W`**, **`--linger seconds`**\
  With no reply at all, wait this long after the last request. The default is 10, and 0 sets no limit.

- **`-w seconds`**\
  Stop after this many seconds, however many requests have gone out.

- **`-s`**, **`--size bytes`**\
  Send this many data bytes after the eight-byte header. The default is 56. A request with fewer than 16 has no room for the time, so its reply shows none. The maximum is 65527.

- **`-I interface`**\
  Send from this interface, or from this address.

- **`-t hops`**\
  The hop limit of the requests, from 0 to 255.

- **`-n`**\
  Print addresses only, and look up no names.

- **`-H`**\
  Print names, even for a numeric *host*.

- **`-q`**, **`--quiet`**\
  Print the heading and the summary only.

- **`-v`**\
  Mark duplicate replies to multicast, and show the echo identifier.

- **`-3`**\
  Always print three decimals of a time.

- **`-4`**\
  Refused here. With ping, it asks for IPv4.

- **`-6`**\
  Use IPv6, which ping6 always does.

- **`-a`**\
  Ring the bell for each reply.

- **`-A`**\
  Send the next request when a reply arrives.

- **`-B`**\
  Keep the source address chosen at the start.

- **`-C`**\
  Connect the socket to the host.

- **`-d`**\
  Set `SO_DEBUG` on the socket.

- **`-D`**\
  Print the time of day before each line, in seconds since 1970.

- **`-e identifier`**\
  Use this echo identifier. 0 picks one, and uses a raw socket.

- **`-f`**\
  Flood: print a dot for each request, and take one back for each reply.

- **`-l number`**\
  Send this many requests at the start without waiting. Only the superuser may send more than 3.

- **`-L`**\
  Do not receive multicast requests on this host.

- **`-m mark`**\
  Mark the packets for the kernel's routing rules.

- **`-M way`**\
  Path MTU discovery: `do`, `want`, `probe`, or `dont`.

- **`-O`**\
  Say which reply is missing before the next request goes out.

- **`-p pattern`**\
  Fill the data with these hexadecimal bytes, at most 16.

- **`-Q class`**\
  The traffic class, from 0 to 255, in decimal, or in hexadecimal after 0x.

- **`-r`**\
  Send only to a host on an attached network.

- **`-S bytes`**\
  The size of the socket's send buffer.

- **`-U`**\
  Time a reply when ping6 reads it, not when it arrives.

- **`-b`**, **`-R`**, **`-T option`**\
  These are for IPv4. They are accepted, and they do nothing here.

- **`-h`**\
  Show the help as an error does, and exit with status 2.

- **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

Flow labels (`-F`) and node information queries (`-N`) are not supported. The long names of [ping(1)](ping.md) work here as well.

## Access

The system must allow an ICMPv6 datagram socket or a raw ICMPv6 socket. A raw socket needs privilege.

## Exit status

- **`0`**\
  A reply came, and with both `-c` and `-w`, all of them.

- **`1`**\
  No reply came, or too few came before the deadline. Also a value for `-c`, `-e`, `-l`, `-m`, `-s`, `-S`, `-t`, or `-w` that is not a whole number, or is out of the option's range.

- **`2`**\
  Another error, such as a usage error or an unknown host. Also a bad value for `-M`, `-p`, `-Q`, or `-T`, and a value for `-i` or `-W` that is empty or negative, contains nan or inf, or is 2147483.648 or more. Without privilege, also more than 3 for `-l`, and an interval under 0.002 seconds, or under 1 second for a multicast or broadcast address.

Other text in a value for `-i` or `-W` is not an error. ping6 prints a warning, uses the number that the value starts with, or 0 if it starts with none, and goes on, so the status can still be 0. For example, `-W 1x` waits one second, and `-W invalid` sets no limit.

## Notes

On a kernel without IPv6 sockets, ping6 reports the error that socket(2) gives and exits with status 2. FreeBSD lets only root open an ICMPv6 socket, so there ping6 needs root.

## Where it works

On FreeBSD `-M` do and `-M` probe forbid fragments, and `-M` want and `-M` dont allow them.

## Related

[ping(1)](ping.md), [traceroute(1)](traceroute.md), [ip(8)](ip.md), icmp6(7)

[Manual page](../../userland/man/pages/man1/ping6.1) · [All commands](README.md)
