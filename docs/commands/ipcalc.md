<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ipcalc.1. Do not edit it by hand. -->

# ipcalc

Calculate the fields of an IPv4 or IPv6 network.

Compared with **ipcalc-ng 1.0.3**, the version in Debian 13, in all of its [56 test cases](../../userland/ipcalc/suite).

> [!NOTE]
> See [Differences](#differences) for what is missing or different.
>
> **Limits:** There is no `-g, --geoinfo` which needs a database of places. It is an error.

## Usage

```
ipcalc [OPTION]... ADDRESS[/PREFIX] [MASK]
ipcalc [OPTION]... -r PREFIX
ipcalc [OPTION]... -d FIRST-LAST
```

Tell what network an address is in, and which addresses the network has. Without options, all fields come out with labels.

PREFIX is the number of bits that all addresses of the network share. For IPv4 it can also be a mask, such as 255.255.255.0, and it can be a word of its own. An address without it is one host. As in C, 020 is a number in octal, and 0x18 one in hexadecimal.

This is the program that Debian calls ipcalc-ng. Debian's package ipcalc has another one, whose options differ.

## Options

Only one of `-c`, `-r`, `-S`, and `-d` can be there, and only `-r` goes with the options that choose fields.

- **`-c`**, **`--check`**\
  Print nothing if the address and the prefix are valid. Otherwise say why not, and exit with 1.

- **`-r PREFIX`**, **`--random-private=PREFIX`**\
  Choose a network of this size at random, from the private ranges of IPv4 (10.0.0.0/8, 172.16.0.0/12, and 192.168.0.0/16) that can hold it. With `-6` or more than 32 bits, it is a private one of IPv6, from fc00::/7. Fewer than 8 bits of IPv4, or 7 of IPv6, are an error, as no private range is so large.

- **`-S PREFIX`**, **`--split=PREFIX`**\
  List the networks of this size that the network has, and how many there are.

- **`-d FIRST-LAST`**, **`--deaggregate=FIRST-LAST`**\
  List the fewest networks that have all addresses from FIRST to LAST and no others.

- **`-i`**, **`--info`**\
  Print all fields with labels, also if other options choose some.

- **`--all-info`**\
  The same with the reverse DNS name and the class.

### Fields

Each prints a line `NAME=VALUE`. The order is always the same, and a value with a space has quotation marks, so that a shell can read the lines.

- **`-a`**, **`--address`**\
  The address.

- **`-m`**, **`--netmask`**\
  The mask as an address.

- **`-p`**, **`--prefix`**\
  The number of bits.

- **`-b`**, **`--broadcast`**\
  The broadcast address. IPv6 has none, and prints nothing.

- **`-n`**, **`--network`**\
  The address of the network.

- **`--reverse-dns`**\
  The name of the network in the reverse DNS. An IPv4 network that does not end at a byte has a range there, as in 80-95.16.172.in-addr.arpa. It is an error if there is no name: for fewer than 8 bits of IPv4, or for IPv6 bits that do not end at a hexadecimal digit.

- **`--minaddr`**, **`--maxaddr`**\
  The lowest and the highest address for a host.

- **`--addrspace`**\
  What the range that the address is in is reserved for.

- **`--addresses`**\
  How many hosts there can be.

- **`-h`**, **`--hostname`**\
  The name of the host with this address, or the address if it has none.

- **`-o NAME`**, **`--lookup-host=NAME`**\
  The address of a host, which takes the place of ADDRESS. So one word with it is the MASK, and of two, the first has no effect.

### Other options

- **`-4`**, **`--ipv4`**; **`-6`**, **`--ipv6`**\
  Take only addresses of this kind.

- **`--class-prefix`**\
  Take the prefix of an IPv4 address without one from its class: 8 bits for A, 16 for B, and 24 for the others.

- **`--no-decorate`**\
  Print only the values of the chosen fields, or only the networks of a list.

- **`-j`**, **`--json`**\
  Print all fields, or the list, as a JSON object. All values are strings.

- **`-s`**, **`--silent`**\
  Say nothing about errors. The exit status tells.

- **`-?`**, **`--help`**; **`-v`**, **`--version`**\
  Show the options or the version.

## Exit status

0, or 1 after an error.

## Differences

ipcalc-ng 1.0.3 differs here:

- `-d` with a range up to 255.255.255.255 does not end there, and one with half of all IPv6 addresses or more aborts.
- `-S` shows only the first 31 digits of the number of addresses, and only one half of ::/0. The number of all IPv6 addresses is missing in all outputs.
- `--reverse-dns` crashes if there is no name, and gives 0-255 for a network of 31 bits that begins at 0.
- A mask with its bits at the wrong end, such as 0.0.0.255, counts there as one of 8 bits. Here it is an error.
- Addresses that begin with 239 are of class D here, and of class E there. The IPv6 block that is discarded is 100::/64, as RFC 6666 has it, and there it begins with 1000:.
- Words that are left over, an unknown option, and `-r` with `-o` are errors here.
- `-r` with a prefix too short for any private range gives a network there that is not private, or only in part. Here it is an error.
- A mask after `-o` NAME has no effect there, unless another word comes before it.
- A name in the DNS that is not one of a host, such as one with a dollar sign, does not count for `-h`, because a shell can run the output.

## Related

[ip(8)](ip.md), [host(1)](host.md)

[Manual page](../../userland/man/pages/man1/ipcalc.1) · [All commands](README.md)
