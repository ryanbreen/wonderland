<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/nameif.8. Do not edit it by hand. -->

# nameif

Name network interfaces after their hardware addresses.

Compared with **net-tools 2.10**, the version in Debian 13, in all of its [19 test cases](../../userland/nameif/suite).

## Examples

Name the interface that has this hardware address.

```sh
nameif lan0 02:00:00:00:00:01
```

## Usage

```
nameif [-c file] [-s] [name mac] ...
```

Give each network interface whose hardware address is *mac* the name *name*. The pairs come from the operands and from a configuration file. The file is `/etc/mactab` when there are no operands and no `-c`. A file that `-c` names is always read, operands or not, and must open. Each line of the file holds a name and an address; # starts a comment, and blank lines are skipped. When several pairs give one address, the last one wins.

nameif lists the interfaces in `/proc/net/dev`, reads each one's address with SIOCGIFHWADDR, and renames a match with SIOCSIFNAME (netdevice(7)). Renaming needs `CAP_NET_ADMIN`, and the kernel renames only an interface that is down. nameif stops at the first rename that fails. Otherwise it reports each pair that matched no interface, and exits with 1 if any did.

The diagnostics carry no program name.

## Options

- **`-c file`**\
  Read the pairs from *file*.

- **`-s`**\
  Report errors through syslog(3) rather than on standard error.

- **`--help`**\
  Print the usage on standard output and exit with 0.

- **`--version`**\
  Print the version and exit with 0.

## Exit status

0 when every pair is applied, and 1 on an error. A usage mistake prints the usage and exits with 0.

## Related

[ifconfig(8)](ifconfig.md), [ip(8)](ip.md), netdevice(7)

[Manual page](../../userland/man/pages/man8/nameif.8) · [All commands](README.md)
