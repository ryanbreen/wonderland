<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/traceroute.1. Do not edit it by hand. -->

# traceroute

Show the routers on the way to a host.

Compared with **traceroute 2.1.6**, the version in Debian 13, in all of its [7 test cases](../../userland/traceroute/suite).

> [!NOTE]
> **What's missing:** ICMP extensions such as MPLS (`-e`), flow labels, DCCP, UDP-Lite, and source routes for IPv6. [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Diagnostics](#diagnostics) · [Access](#access) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Show the way to a host with addresses only.

```sh
traceroute -n example.com
```

Go through a firewall that lets only the web pass, as root.

```sh
traceroute -T -p 443 example.com
```

## Usage

```
traceroute [options] host [length]
```

Each router takes one from a packet's time to live, and the one that finds nothing left sends an error back. traceroute sends packets that start with 1, 2, 3, and so on, up to 30, and prints a line for each number: the name and the address of whoever answered, and how long that took. It sends three packets for each hop, and up to 16 of them are on the way at once. An asterisk stands for one that nobody answered. If the answers of a hop come from several routers, the line names each.

The packets are UDP, to port 33434 and up, one port for each packet. No program is likely to listen there, so the host itself answers that nobody does, and the trace ends.

*length* is the size of a packet with its IP header, up to 65000 bytes. The default is 60, or 80 for IPv6.

Without `-4` and `-6`, the first address of the name decides.

## Options

### Which packets

- **`-I`**, **`--icmp`**\
  Send ICMP echo requests, as ping does.

- **`-T`**, **`--tcp`**\
  Send the packet that opens a TCP connection, to port 80. Many firewalls let it pass. The connection never opens, because this system resets it when the host accepts, so no program on the host sees it. This needs privilege.

- **`-U`**, **`--udp`**\
  Send UDP to one port, which is 53.

- **`-M`**, **`--module name`**\
  Choose the kind by name: `default`, `icmp`, `tcp`, or `udp`.

- **`-p`**, **`--port number`**\
  The port of the host. For the default kind, it is the first one, and for `-I` the first sequence number.

- **`--sport number`**\
  The port to send from. Only one packet is on the way at once then, and traceroute waits up to 5 seconds for it.

- **`-F`**, **`--dont-fragment`**\
  Do not let routers cut packets up. One that is too big for a link ends the trace with !F and the size that fits.

- **`--mtu`**\
  Find the size that fits. The packets start with 65000 bytes, or with *length*, and get smaller as routers refuse them. F= shows a new size at the first packet that needed it. This sends one packet at a time, whatever `-N` says.

- **`-t`**, **`--tos number`**\
  The type of service, or for IPv6 the traffic class, from 0 to 255.

- **`-4`**, **`-6`**\
  Use IPv4 only, or IPv6 only.

### Which way

- **`-f`**, **`--first number`**\
  Start at this hop.

- **`-m`**, **`--max-hops number`**\
  Stop after this hop, at most 255.

- **`-g`**, **`--gateway router`**\
  Go by way of this router (loose source route). Give up to eight, with commas between them or with the option repeated. Most routers drop such packets.

- **`-i`**, **`--interface name`**\
  Send through this network interface.

- **`-s`**, **`--source address`**\
  Send from this address, which has to be one of this system's.

- **`-r`**\
  Send only to a host on an attached network.

### How many, and how long to wait

- **`-q`**, **`--queries number`**\
  Packets for each hop, from 1 to 10.

- **`-N`**, **`--sim-queries number`**\
  Packets on the way at once, at most 512.

- **`-w`**, **`--wait max[,here[,near]]`**\
  Wait at most *max* seconds for an answer, which is 5 by default. If another packet of the same hop has been answered, wait only *here* times as long as that took (3), or else *near* times as long as an answer from a later hop took (10). 0 leaves such a rule out, and *max* alone leaves out both. This is why routers that never answer hardly slow a trace down.

- **`-z`**, **`--sendwait time`**\
  The least time between two packets, in seconds, or in milliseconds if it is over 10. It helps with routers that limit how many errors they send.

### What to show

- **`-n`**\
  Show addresses only, and ask no name servers.

- **`-A`**, **`--as-path-lookups`**\
  Show after each address which autonomous systems announce its network. This asks the registry at whois.radb.net. \[\*] says that it knows none, and \[!!] that it did not answer.

- **`--back`**\
  Show how many hops an answer took, such as `'-5`', if that is not as many as the packet took. This is a guess, because systems start at 64, 128, or 255.

- **`-d`**, **`--debug`**\
  Set `SO_DEBUG` on the sockets, which needs privilege.

- **`-V`**, **`--version`**\
  Show the version and exit.

- **`--help`**\
  Show the help and exit. traceroute without any argument does the same.

## Diagnostics

A mark after a time says why the packet went no further, and the trace ends with that hop:

- **`!N`**, **`!H`**, **`!P`**\
  The network, the host, or the protocol cannot be reached.

- **`!F-size`**\
  The packet is too big for the next link, which takes this size.

- **`!S`**\
  The source route failed.

- **`!X`**\
  A firewall does not let the packet pass.

- **`!V`**, **`!C`**\
  The precedence is not allowed, or it is too low.

- **`!<number>`**\
  Another code of the error "destination unreachable".

## Access

On Linux anybody can use the default kind and `-U`. `-I` needs an ICMP socket, and the setting net.ipv4.ping\_group\_range says who may open one. `-T` needs a raw socket, and so privilege.

On macOS and FreeBSD every kind reads the answers from an ICMP socket. FreeBSD lets only root open one, so there traceroute needs root.

## Exit status

0 after a trace, wherever it ended, 1 if the system refused something that the trace needed, and 2 for a command line that does not work, or a name that is not known.

## Limits

These options of the reference are not built, and traceroute says so and exits with status 2: `-e` (extensions of the errors, such as MPLS), `-l` (flow label), `-D` (DCCP), `-UL` (UDP-Lite), `-P` (any protocol), `-O` (options of a kind), `--fwmark`, and `-g` for IPv6.

`-T`, `-F`, and `--mtu` are not there on macOS and FreeBSD, and `-g`, `-r`, `-t`, and `-T` are not on Breenix.

The reference stops waiting after a few times the round trip even if that is a few microseconds. This traceroute waits at least 10 milliseconds, so an answer on a fast network is not lost while the system is busy.

With `--sport`, the reference takes an answer that comes after its wait for one to the next packet, and shows a wrong router and time. With `-T`, this traceroute tells the two apart and drops the late one. With `-U` it cannot, and does the same as the reference.

## Related

[ping(1)](ping.md), [tracepath(1)](tracepath.md), [whois(1)](whois.md)

[Manual page](../../userland/man/pages/man1/traceroute.1) · [All commands](README.md)
