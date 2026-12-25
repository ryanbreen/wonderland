<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ifconfig.8. Do not edit it by hand. -->

# ifconfig

Inspect or configure an interface.

Compared with **net-tools 2.10**, the version in Debian 13, in all of its [35 test cases](../../userland/ifconfig/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Files](#files) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show all interfaces, also those that are down.

```sh
ifconfig -a
```

Give one an address, and turn it on.

```sh
ifconfig eth0 192.0.2.5/24 up
```

## Usage

```
ifconfig [-a] [-s] [-v] [IFACE]
ifconfig IFACE [inet|inet6] [ADDRESS[/LENGTH]] [WORD]...
```

Without a word after its name, list an interface: its flags, addresses, packet size, hardware address, resources, and counters. Without a name, list all that are up. IFACE may name an alias, such as eth0:1. [ip(8)](ip.md) does more, and shows every address of an interface, where ifconfig shows its first and those that have a label.

## Options

- **`-a`**\
  Include the interfaces that are down.

- **`-s`**\
  Give each interface one line, as netstat `-i` does.

- **`-v`**\
  Accepted. There is no more to say.

Other words change the interface, in the order they are given. All of them are read first, so a wrong one changes nothing. When the kernel refuses a change, ifconfig says so, makes the rest, and exits with a status that is not zero.

- **`up`**, **`down`**\
  Start or stop the interface. To stop an alias deletes it.

- **`ADDRESS[/LENGTH]`**\
  Set the IPv4 address, as a number, a name, or default for 0.0.0.0, and start the interface. LENGTH sets the mask, after all the other words.

- **`netmask MASK`**\
  Set the mask of the address. Its ones must come first.

- **`[-]broadcast [ADDRESS]`**\
  Set the broadcast address and the flag, or clear the flag.

- **`[-]pointopoint [ADDRESS]`**\
  Set the address at the other end and the flag, or clear the flag.

- **`dstaddr ADDRESS`**\
  Set the address at the other end.

- **`add ADDRESS[/LENGTH]`**\
  Add an IPv6 address, or an IPv4 address under the first free alias of the interface. The alias takes the mask of the interface's own address, so an interface without one is refused.

- **`del ADDRESS[/LENGTH]`**\
  Delete an IPv6 address, or the alias that has an IPv4 address. It is an error when no alias has it.

- **`hw ether ADDRESS`**\
  Set the hardware address: six numbers of one or two hexadecimal digits, with colons between them.

- **`mtu N`**\
  Set the largest packet, in bytes.

- **`txqueuelen N`**\
  Set the length of the transmit queue.

- **`name NAME`**\
  Rename the interface. The kernel may ask for it to be down. The words that follow change the interface under its new name.

- **`[-]arp`**, **`[-]promisc`**, **`[-]allmulti`**, **`[-]multicast`**, **`[-]dynamic`**, **`[-]trailers`**\
  Set or clear a flag. `-arp` and `-trailers` set NOARP and NOTRAILERS.

A first word inet is the default. After inet6, only add and del take addresses. The numbers of mtu and txqueuelen are decimal, or hexadecimal after 0x.

## Limits

These words are refused: tunnel, irq, `io_addr`, `mem_start`, media, outfill, keepalive, and metric, the hardware classes other than ether, and the address families other than inet and inet6.

Where the words of the net-tools ifconfig would be used in part, ifconfig refuses them: a number with other characters after it, a hardware address that is too short, a name of an interface longer than 15 bytes, and a mask whose ones do not come first. There, the changes before the wrong word are made. The words after name go to the old name there, which no interface has, so `ifconfig eth0 down name lan0 up` leaves lan0 down.

## Files

- **`/proc/net/dev`**\
  The counters.

- **`/proc/net/if_inet6`**\
  The IPv6 addresses.

- **`/etc/hosts`**\
  The names of addresses. A name that is not there is looked up as the host looks up others.

## Exit status

0 for success, 1 for a wrong word or a refused change, 3 for a word without its value, and 255 when the flags could not be read or written. The last refusal decides it.

## Where it works

On Linux the interfaces come from the kernel's interface requests and from procfs, and changes go through the same requests. macOS has neither, so a live read or change there fails with "network configuration is not supported on this host".

## Related

[ip(8)](ip.md), [netstat(8)](netstat.md), netdevice(7), proc\_pid\_net(5)

[Manual page](../../userland/man/pages/man8/ifconfig.8) · [All commands](README.md)
