<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/getent.1. Do not edit it by hand. -->

# getent

Print entries from account and network databases.

Compared with **GNU C Library 2.41**, the version in Debian 13, in all of its [8 test cases](../../userland/getent/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** The rules of `/etc/nsswitch.conf`, so accounts on a directory server are not found. The databases `aliases` and `netgroup`.

## Examples

Look up an account, by name or by number.

```sh
getent passwd alice
```

Look up the addresses of a host.

```sh
getent ahosts example.com
```

## Usage

```
getent [OPTIONS] DATABASE [KEY ...]
```

Read the named file in `/etc`. With no keys, print records in file order. Otherwise look up each key in turn and continue after a miss. Access to protected account files depends on the caller's permissions.

For passwd and group, use a name or a decimal ID. For shadow and gshadow, use a name. Account output keeps colon separators.

For hosts and ethers, supply a name or an address. The ethers database requires a key. For services, use a name or port, optionally followed by a slash and protocol. For protocols and networks, use a name or number. Network lookups also accept aliases. The rpc database has the programs of `/etc/rpc`, by name or number.

The initgroups database takes the names of accounts, and gives the numbers of the groups in `/etc/group` that list each one. The group that the account itself names is not among them.

A hosts key that the hosts file does not have goes to the name servers, by the rules of resolv.conf(5), with its search list and options. A name is asked for with IPv6 addresses first, and then with IPv4 ones, and its canonical name comes before the names on the way there. An IPv4 address with fewer than four parts, such as 127.1, or with a leading zero in a part answers with the whole address and with itself as the name.

A name in the hosts file answers with its IPv6 addresses, or else with its IPv4 addresses. When several lines have the name, each address gets the names of all of them. A list of every host has only the hosts with an IPv4 address, and shows ::1 as 127.0.0.1, as the original does.

The databases ahosts, ahostsv4, and ahostsv6 need no reverse lookup and show what getaddrinfo(3) gives a program that connects to the key: each address in the order to try it, in one line for each of STREAM, DGRAM, and RAW, with the canonical name in the first. With ahostsv6, IPv4 addresses stand in for IPv6 ones that a name does not have, as in ::ffff:192.0.2.1. When this system has addresses of only one kind, besides the loopback ones, ahosts gives only that kind, and the database of the other kind gives none. Letters outside ASCII are spelled as DNS has them.

The original also has the databases aliases and netgroup. This program does not know them, and ends with status 1. It reads neither nsswitch.conf(5) nor gai.conf(5).

## Options

- **`-A`**, **`--no-addrconfig`**\
  With ahosts, ahostsv4, and ahostsv6, give both kinds of addresses whatever addresses this system has.

- **`-s`**, **`--service [DATABASE:]SERVICE`**\
  Select a source for one database or for all databases. The last applicable choice wins. Use files for local records only or dns for DNS host lookups only.

- **`-i`**, **`--no-idn`**\
  Do not look for a name with letters outside ASCII. The hosts database never does.

- **`-?`**, **`--help`**, **`--usage`**\
  Show the invocation and available databases.

- **`-V`**, **`--version`**\
  Show the program version.

## Exit status

Return 0 on success, 1 for a missing or unknown database, 2 if any key was absent, 3 for an enumeration request on ethers or initgroups, and 64 for an invalid option.

## Where it works

On macOS passwd and group come from the directory service, so they hold every account that [id(1)](id.md) knows. With `-s` files they come from `/etc/passwd` and `/etc/group`, which have only the system's own accounts.

[Manual page](../../userland/man/pages/man1/getent.1) · [All commands](README.md)
