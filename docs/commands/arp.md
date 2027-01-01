<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/arp.8. Do not edit it by hand. -->

# arp

Show or change the table of IPv4 neighbors.

Compared with **net-tools 2.10**, the version in Debian 13, in all of its [35 test cases](../../userland/arp/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Differences:** A hardware address of any length but six octets is refused. The arp of net-tools 2.10 takes one that is too short, and sets octets that nobody gave. Only an address of the type ether can be set. The word auto is refused.

## Usage

```
arp [-vn] [-H TYPE] [-i IFACE] [-a] [HOST]
arp [-v] [-i IFACE] -d HOST [WORD]...
arp [-v] [-i IFACE] -s HOST HWADDR [WORD]...
arp [-v] [-i IFACE] -Ds HOST IFACE [WORD]...
arp [-vD] [-i IFACE] -f [FILE]
```

Show the hardware addresses that the kernel knows for IPv4 hosts, or change them. HOST is an address or a name. When there is nothing to show for a HOST, an interface, or a type, arp says so, and exits with status 0. Changes need network administration privileges.

## Options

- **`-a`**, **`--all`**\
  Show a sentence for each entry in place of the table.

- **`-e`**\
  Show the table, as without this option. Its flags are C for an entry that is complete, M for one that stays, and P for an address that this host answers for.

- **`-s`**, **`--set`**\
  Add the entry of HOST, or replace it. HWADDR has six octets in hexadecimal, with colons between them or in pairs of digits.

- **`-d`**, **`--delete`**\
  Delete the entry of HOST: the one of a neighbor or, when there is none, an address that this host answers for.

- **`-f`**, **`--file`**\
  Add the entries of FILE, or of `/etc/ethers`. Each line has a host and its hardware address, in either order, and any words. An address that comes first needs colons. Empty lines, and lines that begin with #, are skipped. A line that fails is named, the rest are still read, and the status stays 0. A word that is not one of those below ends the run with the number of its line and status 3.

- **`-i`**, **`--device IFACE`**\
  Show or change the entries of one interface.

- **`-D`**, **`--use-device`**\
  With `-s` or `-f`, the address is the name of an interface, whose own address is taken.

- **`-n`**, **`--numeric`**\
  Show addresses in place of names, and look up none. Without it, a name server has two seconds for each address, and after ten seconds of waiting in vain, the other addresses stay numbers for the rest of that minute.

- **`-v`**, **`--verbose`**\
  Count the entries, or say what is done.

- **`-H`**, **`-t`**, **`--hw-type TYPE`**\
  The type of the hardware address: ether, the default, or ash, ax25, netrom, rose, arcnet, dlci, fddi, hippi, irda, x25, or eui64, which only choose what is shown.

- **`-A`**, **`-p`**, **`--protocol FAMILY`**\
  The address family. Only inet has such a table.

- **`-N`**, **`--symbolic`**\
  Show the same, and say that this option is not supported, as net-tools does.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Show the help or the version.

## Words

- **`temp`**\
  Let the kernel forget the entry. Without it, an entry stays.

- **`pub`**\
  Answer for this address. Linux needs the interface, from `-i` or dev.

- **`priv`**\
  Don't, as without pub.

- **`dev IFACE`**\
  The interface.

- **`netmask MASK`**\
  The mask. Linux takes only 255.255.255.255, which changes nothing, and with pub `0.0.0.0`, which makes an interface answer for every address.

- **`trail`**, **`dontpub`**\
  Set the flag of arp(7). Linux ignores the first and refuses the second.

## Exit status

0 when all is well, 3 for a mistake in the options or words, and 255 when a host is not known, the kernel refuses, or there is no entry to delete.

## Where it works

On Linux and Breenix the table comes from proc(5), and changes go through the requests of arp(7). On Breenix this host answers for an address with pub once it forwards packets, and only where the way to the address leads out by another device than the question came by. An older one refuses pub. macOS has neither, so arp fails there with "network configuration is not supported on this host".

## Related

[ip(8)](ip.md), arp(7), ethers(5), proc\_pid\_net(5)

[Manual page](../../userland/man/pages/man8/arp.8) · [All commands](README.md)
