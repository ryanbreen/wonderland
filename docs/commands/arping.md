<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/arping.8. Do not edit it by hand. -->

# arping

Send ARP requests to a neighbour.

Compared with **iputils 20240905**, the version in Debian 13, in all of its [12 test cases](../../userland/arping/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

## Examples

Ask three times on one network who has an address.

```sh
arping -c 3 -I eth0 ADDRESS
```

## Usage

```
arping [options] destination
```

Send ARP requests for *destination* on one interface and report each reply with the replier's hardware address and the round trip time. The first requests are link-layer broadcasts; after the first reply, arping asks the replier directly unless `-b` is given. It sends one request a second until interrupted, or until `-c` or `-w` stops it, and then prints how many it sent and how many replies came.

arping uses a packet socket (packet(7)), which needs `CAP_NET_RAW`. The interface is the one `-I` names, or else the one the route to *destination* uses: the output interface of the route the kernel resolves, asked for with rtnetlink(7)'s `RTM_GETROUTE`, so local and policy routes count. An address given with `-s` is part of that request, so a rule for that source counts too. When the kernel cannot name an interface, arping stops rather than guess. With `-I`, arping looks up no route for the interface and needs no rtnetlink. The interface must be up and able to do ARP.

## Options

- **`-c count`**\
  Stop after *count* requests, or with `-w`, after *count* replies.

- **`-w seconds`**\
  Stop after *seconds* seconds, whatever the interval: no wait runs past them, and no request goes out after them.

- **`-i seconds`**\
  The time between requests, one second by default.

- **`-I interface`**\
  Send on *interface*.

- **`-s address`**\
  The source address to send from, which must be one of this host's.

- **`-f`**\
  Stop at the first reply.

- **`-q`**\
  Print nothing.

- **`-b`**\
  Broadcast every request.

- **`-D`**\
  Duplicate address detection: send from 0.0.0.0 and stop at the first reply, which means the address is in use.

- **`-U`**\
  Unsolicited ARP: announce *destination* as this host's address, to update the neighbours' caches.

- **`-A`**\
  As `-U`, with ARP replies rather than requests.

- **`-V`**, **`--version`**\
  Show the version and exit with 0.

- **`-h`**\
  Show the usage on standard error and exit with 2, as the reference does.

- **`--help`**\
  Show the usage on standard output and exit with 0.

## Exit status

0 when a reply came, and 1 when none did; with `-c` and `-w`, 0 only when *count* replies came. With `-D`, 0 when no reply came, and 1 when one did. `-U` and `-A` exit with 0. A setup failure or a usage mistake exits with 2, and an option value out of range with 1.

## Related

[arp(8)](arp.md), [ip(8)](ip.md), packet(7)

[Manual page](../../userland/man/pages/man8/arping.8) · [All commands](README.md)
