<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/interfaces.5. Do not edit it by hand. -->

# interfaces

Network interfaces for ifup and ifdown.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

One interface has a fixed address for IPv4 and one for IPv6. A VLAN on it asks for its own. More files are read from a directory.

```
auto eth0
iface eth0 inet static
    address 192.0.2.5/24
    gateway 192.0.2.1
iface eth0 inet6 static
    address 2001:db8::5/64

iface eth0.5 inet dhcp

source interfaces.d/*
```

## Usage

```
/etc/network/interfaces
```

The file says how [ifup(8)](ifup.md) configures network interfaces and how [ifdown(8)](ifdown.md) takes them down. A line that starts with # is a comment, and a backslash at the end of a line continues it on the next one. A line starts with a word that says what it is. The words below start a stanza or are a line of their own; other lines belong to the iface or mapping stanza above them.

- **`auto INTERFACE...`**\
  Interfaces for `ifup -a`.

- **`allow-CLASS INTERFACE...`**\
  Interfaces that the option `--allow` *CLASS* selects. "allow-auto" is the same as "auto".

- **`no-auto-down PATTERN...`**\
  Interfaces that `ifdown -a` leaves up.

- **`no-scripts PATTERN...`**\
  Interfaces, or logical names, for which the programs in `/etc/network/if-*.d` do not run.

- **`rename OLD=NEW...`**\
  Give the device *OLD* the name *NEW* when ifup starts, whichever interface it is to configure.

- **`source FILE...`**\
  Read other files at this place. The words can have quotes, variables of the environment, a leading \~, and patterns of the shell, whose matches are read in alphabetical order. Commands in the words are not run; a line with one has a message, and is skipped. A name without a leading slash belongs to the directory of the file with the line. The original looks there for a full name too when the word starts with a quote, so it skips such a file without a message. Files that do not exist are skipped, and so is a file that is being read already. An error in such a file ends only that file.

- **`source-directory DIRECTORY...`**\
  Read the files in a directory whose names consist of letters, digits, underscores, and hyphens.

- **`mapping PATTERN...`**\
  Start a stanza that chooses a logical name.

- **`iface NAME FAMILY METHOD [inherits NAME]`**\
  Start a stanza for the interface or the logical name *NAME*. Several stanzas with one name are used together. After "inherits", the stanza starts with the family, the method, the options, and the commands of another one above it, and the family and the method can be left out.

### Patterns for interfaces

In auto, allow-, and rename lines, and among the arguments of ifup, a word `[VARIABLE]/VALUE[/NUMBER][=LOGICAL]` stands for the present devices that match it. *VALUE* is a pattern of the shell for the name of the device; or for its hardware address, when *VARIABLE* is mac; or for the text of the file `/sys/class/net/DEVICE/VARIABLE`. It can have the groups ?(*A*|*B*), \*(*A*|*B*), +(*A*|*B*), @(*A*|*B*), and !(*A*|*B*), so /!(lo|wl\*) stands for all devices but these. *NUMBER* takes only one of the matches, counted from 1 in the order of the interface numbers.

### Mappings

The lines of a mapping stanza are `script` *PROGRAM* and any number of `map` *TEXT*. When a pattern of the stanza matches the name of the interface, or the logical name that the command line gives it, ifup runs the program with the name of the interface as its argument and the texts of the map lines as its input. The first line that it prints is the logical name. Later mappings that match the logical name are used in the same way.

### Commands

These options are in stanzas of every method, any number of times. The commands run in `/bin/sh` in the order of the file.

- **`pre-up COMMAND`**\
  Before the interface comes up.

- **`up`**, **`post-up COMMAND`**\
  After it comes up.

- **`down`**, **`pre-down COMMAND`**\
  Before it goes down.

- **`post-down COMMAND`**\
  After it goes down.

The programs in `/etc/network/if-pre-up.d` run after the pre-up commands, and those in `if-up.d` after the up commands. The ones in `if-down.d` run before the down commands, and those in `if-post-down.d` before the post-down commands.

The environment of all of them has only these variables: `IFACE`, the device; `LOGICAL`; `ADDRFAM`, the family; `METHOD`; `CLASS`, with `--allow` or `-a`; `MODE`, start or stop; `PHASE`, pre-up, post-up, pre-down, or post-down; `VERBOSITY`, 1 with `-v`; `PATH`; and, for each option of the stanza, a variable such as `IF_ADDRESS` or `IF_DNS_SEARCH`. Any other name can be an option for the use of these programs. When an option is given more than once, its first value counts.

### Options for every method

- **`description TEXT`**\
  The alias of the interface. The first stanza's counts.

### The inet family

- **`loopback`**\
  The loopback interface. If no stanza has this method, ifup and ifdown define one for lo.

- **`static`**\
  An IPv4 address, with these options: `address`, an address, which can have a prefix length and is required; `netmask`, a mask or a prefix length; `broadcast`, an address, or + or `-` for the highest or the lowest one of the network; `metric` and `gateway`, for the default route; `pointopoint`, the address at the other end; `hwaddress`, a hardware address, or random; `mtu`; and `scope`, global, link, or host. Without a mask, the address has that of its class.

- **`manual`**\
  No address. The options are `hwaddress` and `mtu`.

- **`dhcp`**\
  An address from a DHCP server. The first of the clients dhclient, udhcpc, and dhcpcd that is in `/sbin` is used. The options are `hostname`, for udhcpc and dhcpcd; `metric`, for dhclient and dhcpcd; `leasetime` and `vendor`, for dhcpcd; `client`; and `hwaddress`.

- **`bootp`**\
  An address from bootpc, with the options `bootfile`, `server`, and `hwaddr`.

- **`ppp`**\
  A connection by pon and poff, with the options `provider`, `unit`, and `options`.

- **`wvdial`**\
  A connection by wvdial, with the option `provider`.

- **`ipv4ll`**\
  A link-local address from avahi-autoipd.

### The inet6 family

- **`auto`**\
  Addresses from the routers. The options are `privext`, 0, 1, or 2 for addresses that change; `accept_ra`, 0, 1, or 2, which is the default here; `dhcp`, 1 to run dhclient too; `request_prefix`, 1 to have it ask for a prefix; and `ll-attempts` and `ll-interval`, how often and with what pause to look for the link-local address that dhclient needs, by default 60 times, with 0.1 seconds between them.

- **`loopback`**\
  The address ::1.

- **`static`**\
  An IPv6 address, with these options: `address`, which can have a prefix length and is required; `netmask`, the prefix length; `metric` and `gateway`, for the default route; `hwaddress`; `mtu`; `accept_ra`, by default 0 with a gateway, and otherwise unchanged; `autoconf`, by default 0; `privext`; `scope`; `preferred-lifetime`; and `dad-attempts` and `dad-interval`, how often and with what pause to look whether duplicate address detection is done, by default 60 times, with 0.1 seconds between them. With 0 attempts, the address is used without the detection. If the time is not enough, the interface fails.

- **`manual`**\
  No address. The options are `hwaddress` and `mtu`.

- **`dhcp`**\
  An address from dhclient, with the options `hwaddress`, `accept_ra`, by default 1, `autoconf`, `request_prefix`, `ll-attempts`, and `ll-interval`.

## Limits

These methods are not supported, and an interface that uses one fails with a message: tunnel of inet; tunnel, v4tunnel, and 6to4 of inet6; and all methods of the families can and ipx. Stanzas with them are read, so other interfaces of the same file work. On Breenix, the methods of inet can set addresses, default routes, the MTU, and DHCP without options, and their other commands fail with a message. Those of inet6 set addresses and routes, and take what routers advertise unless `accept_ra` is 0. An older Breenix has no such setting, and always takes it. The kernel asks a DHCPv6 server for an address, or for other settings, when a router says so, and the method and the option dhcp of inet6 add nothing to that.

## Related

[ifup(8)](ifup.md), [ifdown(8)](ifdown.md), [ifquery(8)](ifquery.md), [ip(8)](ip.md), [run-parts(8)](run-parts.md)

[Manual page](../../userland/man/pages/man5/interfaces.5) · [All commands](README.md)
