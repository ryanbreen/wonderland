<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/traceroute.1. Do not edit it by hand. -->

# traceroute

Trace IPv4 hops to a destination.

Compared with **GNU Inetutils 2.6**, the version in Debian 13, in all of its [3 test cases](../../userland/traceroute/suite).

> [!NOTE]
> **What's missing:** The names of the hops, and options for the first hop, the port, and the type of service.

## Examples

Show the way to a host, with at most 20 hops.

```sh
traceroute -m 20 example.com
```

## Usage

```
traceroute [-nI] [-m hops] [-w seconds] [-q tries] destination
```

Send UDP probes starting at port 33434, increasing the time to live from one hop. Each hop lists responding addresses and delays in milliseconds. An asterisk denotes a missing reply. Port unreachable from the intended destination indicates arrival in UDP mode.

## Options

- **`-n`**\
  Display numeric addresses, the default.

- **`-I`**, **`--icmp`**\
  Send ICMP echo requests and wait for a matching echo reply. The system must permit ICMP sockets.

- **`-m`**, **`--max-hop`**\
  Limit the distance to between 1 and 255 hops. The default is 64.

- **`-q`**, **`--tries`**\
  Send between 1 and 255 probes per hop. The default is three.

- **`-w`**, **`--wait`**\
  Allow this many seconds per probe. The default is three.

## Access

On macOS and FreeBSD both modes read the answers from an ICMP socket. FreeBSD lets only root open one, so there traceroute needs root.

## Diagnostics

!N, !H, and !S report network, host, and source-route failures. !P means protocol unreachable, !F means fragmentation needed, and !X means communication is prohibited. !U means the host is isolated. !T reports a type-of-service failure or a reassembly timeout.

## Exit status

Zero indicates arrival. Failure to reach the destination returns a nonzero status.

[Manual page](../../userland/man/pages/man1/traceroute.1) · [All commands](README.md)
