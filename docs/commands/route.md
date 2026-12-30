<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/route.8. Do not edit it by hand. -->

# route

List the kernel's routes, or change one.

Compared with **net-tools 2.10**, the version in Debian 13, in all of its [44 test cases](../../userland/route/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: only shows the routes · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Files](#files) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show the routes, with numbers in place of names.

```sh
route -n
```

## Usage

```
route [-nNvee] [-FC] [-4] [-6] [-A FAMILY]
route [-4] [-6] {add|del} [-net|-host] DEST [WORD]...
```

Without add or del, list the routes of the main table. The flags are U for a route in use, ! for one that refuses, G for a gateway, H for a host, D and M for one that the kernel made or changed, and R for one to reinstate. [ip(8)](ip.md) shows more, and the other tables.

Names of addresses come from `/etc/hosts`, then from a name server, and names of networks from `/etc/networks`. A name server has two seconds for each address, which `-n` saves. After ten seconds of waiting in vain, the other addresses stay numbers for the rest of that minute. A name is kept for a minute.

## Options

- **`-n`**, **`--numeric`**\
  Show addresses as numbers.

- **`-e`**, **`--extend`**\
  Show the packet size, the window, and the round trip in place of the metric and the uses. Twice, show all of them.

- **`-4`**, **`--inet`**, **`-6`**, **`--inet6`**\
  Take IPv4, which is the default, or IPv6. Both may be listed.

- **`-A FAMILY[,FAMILY]`**\
  Take these families: inet, also called ip and tcpip, or inet6.

- **`-F`**, **`--fib`**\
  List the routes, as without it. It is of use with `-C`.

- **`-C`**, **`--cache`**\
  List the cache of routes. Linux keeps none for IPv4, so only the heading is shown.

- **`-N`**, **`--symbolic`**, **`-v`**, **`--verbose`**\
  Accepted. They change nothing.

- **`-V`**, **`--version`**, **`-h`**, **`--help`**\
  Show the version, or a short help.

### Changes

`route add` adds a route and `route del` deletes the first that fits. Both need the privilege to administer the network. All words are read first, so a wrong one changes nothing.

DEST is default, an address, a name, or a network with the length of its prefix after a slash. An address without a length is a host, and `-net` and `-host` say which it is. A name is looked for in `/etc/networks`, then as a host.

- **`gw ADDRESS`**\
  Send packets by this next hop. gateway is the same.

- **`netmask MASK`**\
  Set the mask of the network, in place of a length.

- **`metric N`**\
  Set the metric, up to 32766. Without it, an IPv6 route has the metric 1.

- **`mss N`**, **`mtu N`**\
  Set the largest packet, from 64 to 65536 bytes.

- **`window N`**\
  Set the TCP window, at least 128 bytes.

- **`irtt N`**\
  Set the first round trip, in milliseconds up to 65535.

- **`reject`**\
  Refuse what goes there, rather than send it.

- **`mod`**, **`dyn`**, **`reinstate`**\
  Set the flag M, D, or R. The kernel may not keep it.

- **`[dev] IFACE`**\
  Send packets by this interface. The word dev, or device, may be left out at the end.

An IPv6 route takes gw, metric, mod, dyn, and dev alone.

## Limits

The families ax25, netrom, rose, ipx, ddp, and x25 are refused, and so is `route flush`, which the net-tools route refuses too.

Where the words of the net-tools route would be used in part or passed over, route refuses them with status 3: a number with other characters after it or that does not fit, an option that is not known, a word given twice, the length 0 for a host, and for IPv6 a word that it does not take.

A name may stand for the gateway of an IPv6 route, where the net-tools route takes a number alone.

After `-net`, the length 32 is the mask of one address. The net-tools route drops it there, so its `route del -net 0.0.0.0/32` deletes the default route.

## Files

- **`/proc/net/route`**\
  The IPv4 routes.

- **`/proc/net/ipv6_route`**\
  The IPv6 routes.

- **`/etc/hosts`**, **`/etc/networks`**\
  The names of hosts and networks.

## Exit status

0 for success, 1 for routes that cannot be read or a family that is not known, 3 for a wrong word, 6 for a host that is not known, and 7 for a change that the kernel refused.

## Where it works

On Linux the routes come from procfs, and changes go through the kernel's route requests. macOS has neither, so a live read or change there fails with "network configuration is not supported on this host".

FreeBSD tells the routes, and route shows them. A change fails there with the same message. The system's `/sbin/route` makes changes.

## Related

[ip(8)](ip.md), [netstat(8)](netstat.md), proc\_pid\_net(5)

[Manual page](../../userland/man/pages/man8/route.8) · [All commands](README.md)
