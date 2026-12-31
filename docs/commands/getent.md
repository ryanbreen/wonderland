<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/getent.1. Do not edit it by hand. -->

# getent

Print entries from account and network databases.

Compared with **GNU C Library 2.41**, the version in Debian 13, in all of its [12 test cases](../../userland/getent/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** An empty list of sources finds nothing.

## Examples

Look for a host in the hosts file alone.

```sh
getent -s files hosts printer
```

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

Look for entries where nsswitch.conf(5) says that the database has them, which is mostly the file of that name in `/etc`. With no keys, print all entries in their order. Otherwise look up each key in turn and continue after a miss. Access to protected account files depends on the caller's permissions.

For passwd and group, use a name or a decimal ID. For shadow and gshadow, use a name. Account output keeps colon separators.

For hosts and ethers, supply a name or an address. The ethers database requires a key. For services, use a name or port, optionally followed by a slash and protocol. For protocols and networks, use a name or number. Network lookups also accept aliases. The number of a network is read as a whole address, so 127.0 finds 127.0.0.0, but 127 means 0.0.0.127. The rpc database has the programs of `/etc/rpc`, by name or number.

The aliases database shows where `/etc/aliases` sends the mail of a name, with the members of the files that `:include`: names there. Such a file includes no other one: the word is shown as it stands, as in the original. A pipe, a device, or anything else but a regular file counts as empty, where the original waits for a pipe without an end.

For netgroup, one key gives the hosts, users, and domains of that group in `/etc/netgroup` and of the groups in it. With four keys, a group, a host, a user, and a domain, it shows whether the group has them, as 1 or 0, and the exit status is 0 for both. Another number of keys gives nothing.

The initgroups database takes the names of accounts, and gives the numbers of the groups in `/etc/group` that list each one. The group that the account itself names is not among them.

The name servers get a hosts key by the rules of resolv.conf(5), with its search list and options. A name is looked for with IPv6 addresses in all sources first, and then with IPv4 ones, and the canonical name that the servers give comes before the names on the way there. An IPv4 address with fewer than four parts, such as 127.1, or with a leading zero in a part answers with the whole address and with itself as the name.

A name in the hosts file answers with its IPv6 addresses, or else with its IPv4 addresses. When several lines have the name, each address gets the names of all of them. A list of every host has only the hosts with an IPv4 address, and shows ::1 as 127.0.0.1, as the original does.

The databases ahosts, ahostsv4, and ahostsv6 need no reverse lookup and show what getaddrinfo(3) gives a program that connects to the key: each address in the order to try it, in one line for each of STREAM, DGRAM, and RAW, with the canonical name in the first. With ahostsv6, IPv4 addresses stand in for IPv6 ones that a name does not have, as in ::ffff:192.0.2.1. When this system has addresses of only one kind, besides the loopback ones, ahosts gives only that kind, and the database of the other kind gives none. Letters outside ASCII are spelled as DNS has them.

## Options

- **`-A`**, **`--no-addrconfig`**\
  With ahosts, ahostsv4, and ahostsv6, give both kinds of addresses whatever addresses this system has.

- **`-s`**, **`--service [DATABASE:]SERVICE`**\
  Use these sources in place of those in nsswitch.conf(5), for one database or for all. SERVICE is written as there, so `-s` 'files dns' has two. The last applicable choice wins, and one that makes no sense does not count, unless it starts with a bracket and so has no sources. The groups of initgroups come from the same place in any case.

- **`-i`**, **`--no-idn`**\
  Do not look for a name with letters outside ASCII. The hosts database never does.

- **`-?`**, **`--help`**, **`--usage`**\
  Show the invocation and available databases.

- **`-V`**, **`--version`**\
  Show the program version.

## Sources

A line of `/etc/nsswitch.conf` has the sources of a database in the order to ask them, such as

```
hosts: files [NOTFOUND=return] dns
```

The words in brackets say what follows an answer of the source before them. A status, SUCCESS, NOTFOUND, UNAVAIL, or TRYAGAIN, has the action return, continue, or merge. An exclamation mark before it means all others. Without them the first source that has the entry ends the search, and merge adds the members that a group has in the next source. The databases without a line, or without the file, come from files, and hosts from files and then dns.

A name server that gives no answer, fails, or refuses counts as UNAVAIL for a name, as in the original. So `[UNAVAIL=return]` after dns ends the search then, and `[TRYAGAIN=return]` does not.

These sources are known:

- **`files`**\
  The file in `/etc`.

- **`dns`**\
  The name servers, for hosts, and for the names of networks. A network has a PTR record whose name is its number, as in RFC 1101, such as 0.2.0.192.in-addr.arpa for 192.0.2.0. The numbers of networks are not asked for there.

- **`myhostname`**\
  This machine, for hosts: its name as [hostname(1)](hostname.md) shows it now, localhost, and the names that end in `.localhost`. The addresses of its own name are those of its interfaces, or ::1 and 127.0.0.2 if there are none. On Linux and Breenix, `_gateway` is the routers of the default routes, the one with the smallest metric first, and `_outbound` is the addresses of this machine that packets to them come from.

- **`systemd`**, **`extrausers`**\
  On Linux, for passwd, group, and initgroups: the services of systemd and the files of nss-systemd(8), and the files in `/var/lib/extrausers`.

- **`compat`**\
  For passwd, group, and shadow, the file too. A line that starts with a minus hides the name behind it, and one that starts with a plus is about another source, such as NIS.

Every other source, such as sss, ldap, resolve, or mdns4, is a library for the C library of the system, and no library of a source comes into this program. On Linux, the getent of the system, `/usr/bin/getent`, answers a question about such a source, if that is not one of these programs and only root can change it. Then all sources of the line are asked by that one, in their order. So are the lines with a plus, and those with systemd and extrausers. Where this program is `/usr/bin/getent` itself, systemd-userdbd.service(8) answers for the accounts of such a source, if it runs. Otherwise the source counts as unavailable, and the search goes on with the next one. Those that were never set up, which [id(1)](id.md) tells about, count so too.

The other programs look up a host in the same way. If the line hosts has a source other than files, dns, and myhostname that the search can come to, the getent of the system has the last word about every name, found or not. If it says nothing for 20 seconds, it is ended. It does not say why it finds nothing. So these programs call the failure a temporary one if it took more than 2 seconds, or if no name server answers a question about the root of all names. They do not say when a host only lacks an address of the kind that was wanted.

A line that makes no sense leaves all databases without entries, as in the original.

## Exit status

Return 0 on success, 1 for a missing or unknown database, 2 if any key was absent, 3 for an enumeration request on ethers, initgroups, or netgroup, and 64 for an invalid option.

## Where it works

On macOS passwd and group come from the directory service, so they hold every account that [id(1)](id.md) knows, unless there is an `/etc/nsswitch.conf` with a line for them. With `-s` files they come from `/etc/passwd` and `/etc/group`, which have only the system's own accounts.

In `/etc/nsswitch.conf` of FreeBSD, compat stands for the file alone in each database but those of accounts.

[Manual page](../../userland/man/pages/man1/getent.1) · [All commands](README.md)
