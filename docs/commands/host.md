<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/host.1. Do not edit it by hand. -->

# host

Ask name servers about a name or an address.

Compared with **BIND 9 9.20.30**, the version in Debian 13, in 68 of its [69 test cases](../../userland/host/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [International names](#international-names) · [Exit status](#exit-status) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

The mail servers of a domain.

```sh
host -t MX example.com
```

The name of an address.

```sh
host 192.0.2.1
```

The hosts of a zone, from a server that allows it.

```sh
host -l example.com 192.0.2.1
```

## Usage

```
host [OPTION...] NAME [SERVER]
```

Ask a name server about NAME, and say what it knows in one sentence for each record. Without a type, show the IPv4 and IPv6 addresses, the mail servers, and the HTTPS records. When NAME is an alias, the later questions are about the name that it stands for. When NAME is an IPv4 or IPv6 address, show the name that it belongs to.

SERVER is an address or a name, and every address of a name is tried in turn. Without one, host asks the servers in `/etc/resolv.conf`, or this host when it lists none. A server that fails is passed over for the next one, and so is one from that file that does not ask other servers for us. The last one's reply is taken as it is.

Options come before NAME, and one after it is taken for SERVER.

## Options

- **`-4`**, **`-6`**\
  Ask over IPv4 only, or over IPv6 only.

- **`-a`**\
  Show the whole reply for all of the name's records, as `-v` `-t` ANY does.

- **`-A`**\
  Like `-a`, but leave out RRSIG, NSEC, and NSEC3 records.

- **`-c CLASS`**\
  Ask in this class: IN, CH, HS, or ANY. Without `-t`, only for an address.

- **`-C`**\
  Ask each name server of the zone NAME once for the zone's SOA record, to see whether they agree. The exit status is 1 when none of them answers. A type after `-C` is asked for in place of the name servers, so then there is nothing to compare, and nothing is shown.

- **`-d`**, **`-v`**\
  Show the whole reply: its header, its sections, its size, and the time that it took.

- **`-l`**\
  List the zone NAME, with a transfer (AXFR). Show its addresses, name servers, and pointers, or the records of the type that `-t` gives.

- **`-N DOTS`**\
  Try a name with fewer dots than this in the search list first. The default is 1, or the number that `/etc/resolv.conf` gives.

- **`-p PORT`**\
  Ask at this port instead of 53.

- **`-r`**\
  Do not ask the server to ask other servers.

- **`-R TRIES`**\
  Ask again this often when no reply comes over UDP. The default is 1.

- **`-s`**\
  Take a server's failure (SERVFAIL) as the answer, and ask no other server. As in the original, a failure from a server of `/etc/resolv.conf` that does not ask other servers for us is still passed over, unless `-r` is given.

- **`-t TYPE`**\
  Ask for this type, by its name or as TYPE and a number. AXFR shows the whole zone, as `-l` `-v` does for every type. `IXFR=SERIAL` shows what changed in the zone since that serial number, over TCP. The number is 0 without one.

- **`-T`**, **`-U`**\
  Ask over TCP, or over UDP. UDP is the default, except for a transfer and for `-t` ANY. With `-a`, it is UDP too, as in the original. A reply that is too long for UDP is asked for again over TCP.

- **`-w`**\
  Wait for a reply without end.

- **`-W SECONDS`**\
  Wait this long for a reply. The default is 5 seconds over UDP and 10 over TCP. A transfer has this time for each message.

- **`-i`**, **`-m FLAG`**, **`-n`**\
  Accepted, and do nothing, as in the original.

- **`-V`**, **`--version`**\
  Show the version.

- **`--help`**\
  Show a summary of the options.

## International names

International names are for a UTF-8 locale, and not when `IDN_DISABLE` is in the environment, whatever its value. A name with other letters than those of ASCII is then asked for in its xn-- form (UTS 46), and one that has no such form as it is. The names in replies are shown in their xn-- form.

## Exit status

0 when a server answered, also when it has no record of the type, 1 when the name does not exist, the server failed, no server replied, an option is wrong, or some output could not be written, and 2 when the type or the class is unknown.

## Files

- **`/etc/resolv.conf`**\
  The servers, the search list, and the options ndots and timeout. A link-local server has its interface after it, as in fe80::1%eth0, and host shows it with the number of the interface, as in fe80::1%2. As in the original, host stops when a line names a server that is no address, an interface that this host does not have, or a number that is not one. The search list is not for a name that ends in a dot.

## Limits

A value that is not a number, and a port above 65535, are errors. The original takes a number from what it can, and goes on. With `-C`, host takes the addresses that come with the name servers. The original looks each server up with this host's own resolver, and stops when that knows none of them. The original asks the servers all at once, and the last of them to finish decides what it says: it can report that none could be reached after one that answered. A server that does not ask others for us still counts for a transfer, where the original goes on to the next. A transfer that ends early is reported once with exit status 1. The original tries again, and then exits with 0. It also exits with 0 when its output is lost, for example on a full disk. For both, a reader that closes the pipe early is no error.

A reply over UDP that ends in the middle of a record is an error, even when it says that it is cut short, as in the original. [dig(1)](dig.md) asks again over TCP then, and `-T` asks over TCP from the start.

An address record of the class CH is read as the four bytes of one of the class IN. The original reads another form there, so it shows other text for such a reply, or calls it a bad packet.

## Related

[dig(1)](dig.md), [nslookup(1)](nslookup.md), [getent(1)](getent.md)

[Manual page](../../userland/man/pages/man1/host.1) · [All commands](README.md)
