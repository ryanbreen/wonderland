<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ipmaddr.8. Do not edit it by hand. -->

# ipmaddr

Show and change an interface's multicast addresses.

Compared with **net-tools 2.10**, the version in Debian 13, in all of its [15 test cases](../../userland/ipmaddr/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Show the multicast addresses of one interface.

```sh
ipmaddr show dev lo
```

## Usage

```
ipmaddr [add | del] address dev interface
ipmaddr show [dev interface] [ipv4 | ipv6 | link | all]
ipmaddr -V
```

`show` lists each interface's multicast groups by index: link-layer groups from `/proc/net/dev_mcast`, IPv4 groups from `/proc/net/igmp`, and IPv6 groups from `/proc/net/igmp6`, with each group's user count when it is more than one. A table the kernel lacks is skipped. A word that is no keyword names the interface to show, as dev does. Without a command, ipmaddr shows all.

`add` and `del` join and leave a link-layer group, given as hex bytes that colons may separate, with SIOCADDMULTI and SIOCDELMULTI (netdevice(7)). They need `CAP_NET_ADMIN`.

Commands may be shortened to a prefix, and so may the options, of the spellings below. The usage text names `-version`, as the reference's does, but `-version` and `-help` are usage mistakes (status 3): the long forms of `-V` and `-h` take two dashes. The diagnostics carry no program name.

## Options

- **`-V`**, **`--version`**\
  Show the version and exit.

- **`-h`**, **`--help`**\
  Show the usage on standard output and exit.

- **`-s`**, **`-stats`**\
  Accepted and ignored.

## Exit status

0 on success, 1 when the kernel refuses a change, and 3 on a usage mistake.

## Where it works

macOS and FreeBSD have none of these tables, so ipmaddr fails there with status 1.

## Related

[ip(8)](ip.md), netdevice(7), proc(5)

[Manual page](../../userland/man/pages/man8/ipmaddr.8) · [All commands](README.md)
