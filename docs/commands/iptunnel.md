<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/iptunnel.8. Do not edit it by hand. -->

# iptunnel

Show and change IP tunnels.

Compared with **net-tools 2.10**, the version in Debian 13, in all of its [13 test cases](../../userland/iptunnel/suite).

[Where it works](#where-it-works) says how the systems differ.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Parameters](#parameters) · [Diagnostics](#diagnostics) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Make a GRE tunnel between two hosts.

```sh
iptunnel add tun1 mode gre remote REMOTE local LOCAL ttl 64
```

Show it.

```sh
iptunnel show tun1
```

## Usage

```
iptunnel [-s] show [NAME] [PARAMETER]...
iptunnel add | change | del [NAME] [PARAMETER]...
iptunnel -V | --version | -h | --help
```

Create, change, delete, and show devices that carry packets inside IPv4: IPv4 (mode ipip), IPv6 (mode sit), or either with the GRE protocol (mode gre). [ip(8)](ip.md) does the same with its tunnel object.

A word can be cut short: a for add, d for del, and s for show. list is the same as show. With `-s`, show also prints each tunnel's counters.

show without NAME prints every tunnel, and with an address, a device, or a key only those that match it. With a mode and no NAME, show prints only the base device of that mode (tunl0, gre0, or sit0), whatever the other parameters select. A DEVICE that does not exist is still an error. add without NAME lets the kernel name the device. A change needs the `CAP_NET_ADMIN` capability.

## Parameters

- **`mode ipip | gre | sit`**\
  The kind of tunnel. A NAME that starts with one of these words needs no mode.

- **`remote ADDR`**, **`local ADDR`**\
  The addresses at the two ends, or any. A multicast remote address needs a local one.

- **`dev DEVICE`**\
  The device that carries the tunnel's packets.

- **`ttl N | inherit`**\
  The time to live of the outer packets, 1 to 255, or that of the packet inside.

- **`tos N | inherit`**\
  The type of service, in hexadecimal, or that of the packet inside.

- **`key K`**, **`ikey K`**, **`okey K`**\
  The GRE key, in both directions, in, or out: a number or a dotted quad.

- **`seq`**, **`iseq`**, **`oseq`**\
  GRE sequence numbers.

- **`csum`**, **`icsum`**, **`ocsum`**\
  GRE checksums.

- **`nopmtudisc`**\
  Do not discover the path's MTU. A fixed ttl needs the discovery.

## Diagnostics

A diagnostic from the kernel starts with "ioctl:" and has no program name, as in net-tools. "ioctl: No such device" means that there is no such tunnel, or that the kernel lacks the kind.

## Exit status

0 on success. 1 for an address that is not one, 3 for bad usage, and 255 when a tunnel is refused.

## Where it works

FreeBSD and macOS have no such tunnels. Every request fails there with status 1 or 255.

## Related

[ip(8)](ip.md), [ifconfig(8)](ifconfig.md), [route(8)](route.md), netdevice(7)

[Manual page](../../userland/man/pages/man8/iptunnel.8) · [All commands](README.md)
