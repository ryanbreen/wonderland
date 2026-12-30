<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ping.1. Do not edit it by hand. -->

# ping

Measure echo delivery and delay.

Compared with **iputils 20240905**, the version in Debian 13, in all of its [18 test cases](../../userland/ping/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Access](#access) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Ask a host four times for an answer.

```sh
ping -c 4 example.com
```

Find the largest packet that reaches a host whole, here one of 1500 bytes.

```sh
ping -c 1 -M do -s 1472 example.com
```

## Usage

```
ping [options] host
```

Send ICMP echo requests to *host* until interrupted or the count is reached, and print each reply and the totals. The totals give the shortest, the average, and the longest round trip, and how far the times are from their average (mdev). "pipe" is the most requests that were under way at once.

*host* is a name, an IPv4 address, or an IPv6 address. The short forms of an IPv4 address work too, such as 127.1. A link-local IPv6 address needs the interface as well. Add a percent sign and its name to the address, as in `%eth0`, or use `-I`.

A second reply to the same request is marked "(DUP!)" and counted apart. A reply with a wrong checksum is marked "(BAD CHECKSUM!)" and counts as no reply, one that is shorter than its request is marked "(truncated)", and for one whose data changed ping shows the first wrong byte and all of the data. When a router or the host itself reports an error instead, ping shows the sender and the reason, such as "Time to live exceeded".

The interrupt signal prints the totals and stops. The quit signal prints the totals so far and goes on.

## Options

- **`-c`**, **`--count number`**\
  Stop after this many replies. With `-w`, wait for them until the deadline.

- **`-i`**, **`--interval seconds`**\
  Allow this many seconds between requests, with a fraction if needed. The default is 1.

- **`-W`**, **`--linger seconds`**\
  With no reply at all, wait this long after the last request. The default is 10, and 0 sets no limit.

- **`-w`**, **`--timeout seconds`**\
  Stop after this many seconds, however many requests have gone out.

- **`-s`**, **`--size bytes`**\
  Send this many data bytes after the eight-byte header. The default is 56. A request with fewer than 16 has no room for the time, so its reply shows none. The maximum is 65507, 65467 with `-R` or `-T`, or 65527 for IPv6.

- **`-I interface`**\
  Send from this interface, or from this address. The option can be given twice, for one of each.

- **`-t`**, **`--ttl number`**\
  The time to live of the requests, or for IPv6 their hop limit, up to 255. A router that gets a request with 1 sends an error back.

- **`-n`**, **`--numeric`**\
  Print addresses only, and look up no names.

- **`-H`**\
  Print names, even for a numeric *host*. Without `-n` and `-H`, a name that you type gets the names of its replies. With the variable `IPUTILS_PING_PTR_LOOKUP` set to 0, none does.

- **`-q`**, **`--quiet`**\
  Print the heading and the summary only.

- **`-v`**, **`--verbose`**\
  Mark duplicate replies to a multicast or broadcast address, and show the echo identifier where a raw socket or `-e` chose it.

- **`-3`**\
  Always print three decimals of a time.

- **`-4`**, **`--ipv4`**\
  Use IPv4 only.

- **`-6`**, **`--ipv6`**\
  Use IPv6 only. Without either option, the first address of the name decides.

- **`-a`**\
  Ring the bell for each reply.

- **`-A`**\
  Send the next request when a reply arrives.

- **`-b`**\
  Allow a broadcast address, which several hosts can answer.

- **`-B`**\
  Keep the source address chosen at the start.

- **`-C`**\
  Connect the socket to the host.

- **`-d`**, **`--debug`**\
  Set `SO_DEBUG` on the socket.

- **`-D`**\
  Print the time of day before each line, in seconds since 1970.

- **`-e identifier`**\
  Use this echo identifier. 0 picks one, and uses a raw socket.

- **`-f`**, **`--flood`**\
  Flood: print a dot for each request, and take one back for each reply. Requests go out as fast as replies come, or 100 times a second. Only the superuser may do that. Others need `-i` with at least 0.002.

- **`-l`**, **`--preload number`**\
  Send this many requests at the start without waiting. Only the superuser may send more than 3.

- **`-L`**\
  Do not receive multicast requests on this host.

- **`-m mark`**\
  Mark the packets for the kernel's routing rules.

- **`-M way`**\
  Path MTU discovery: `do`, `want`, `probe`, or `dont`.

- **`-O`**\
  Say which reply is missing before the next request goes out.

- **`-p`**, **`--pattern pattern`**\
  Fill the data with these hexadecimal bytes, at most 16.

- **`-Q class`**\
  The type of service, or for IPv6 the traffic class, from 0 to 255, in decimal, or in hexadecimal after 0x.

- **`-r`**, **`--ignore-routing`**\
  Send only to a host on an attached network.

- **`-R`**, **`--route`**\
  Ask each router to record its address, and show the route of each reply. An IPv4 header has room for nine, and many hosts drop such a packet.

- **`-S bytes`**\
  The size of the socket's send buffer.

- **`-U`**\
  Time a reply when ping reads it, not when it arrives.

- **`-T kind`**\
  Ask each router for its time of day, in milliseconds. With `tsonly` there is room for nine, and with `tsandaddr` for four with their addresses. The first is shown as it is, and each other one as the difference from the one before it.

- **`-h`**\
  Show the help as an error does, and exit with status 2.

- **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

`-b`, `-R`, and `-T` do nothing for an IPv6 address.

## Access

The system must allow an ICMP datagram socket, or a raw one, which needs privilege. On Linux the setting net.ipv4.ping\_group\_range says who may open the first kind. FreeBSD has only the raw one, so there ping needs root. `-m` needs privilege too. Without it, ping says so, and goes on without the mark.

## Exit status

- **`0`**\
  A reply came, and with both `-c` and `-w`, all of them.

- **`1`**\
  No reply came, or too few came before the deadline. Also a value for `-c`, `-e`, `-l`, `-m`, `-s`, `-S`, `-t`, or `-w` that is not a whole number, or is out of the option's range.

- **`2`**\
  Another error, such as a usage error or an unknown host. Also a bad value for `-M`, `-p`, `-Q`, or `-T`, and a value for `-i` or `-W` that is empty or negative, contains nan or inf, or is 2147483.648 or more. Without privilege, also more than 3 for `-l`, and an interval under 0.002 seconds, or under 1 second for a multicast or broadcast address.

Other text in a value for `-i` or `-W` is not an error. ping prints a warning, uses the number that the value starts with, or 0 if it starts with none, and goes on, so the status can still be 0. For example, `-W 1x` waits one second, and `-W invalid` sets no limit.

## Limits

These are not built, and ping says so and exits with status 2: flow labels (`-F`), node information queries (`-N`), time stamps from hosts that you name (`-T tsprespec`), and a path of several hosts for the requests to take.

With `-v`, the reference also shows its sockets and what the name lookup gave. With `-r` and a host that no attached network has, it waits without a word, and this ping reports each request that cannot be sent.

If `/etc/hosts` has only addresses of the other kind for a host, the reference fails with `-4` or `-6`. This ping asks the name servers then.

macOS has no setting for `-M` and `-m`, and FreeBSD none for `-m`. Breenix takes the mark of `-m`, but no route goes by it. On FreeBSD `-M` do and `-M` probe forbid fragments, and `-M` want and `-M` dont allow them. FreeBSD does not say which size a path allows. FreeBSD lets root send to a broadcast address without being asked, so there ping does so without `-b` too.

## Related

[ping6(1)](ping6.md), [traceroute(1)](traceroute.md), [tracepath(1)](tracepath.md)

[Manual page](../../userland/man/pages/man1/ping.1) · [All commands](README.md)
