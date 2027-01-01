<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/tcpdump.8. Do not edit it by hand. -->

# tcpdump

Show the packets of a network interface or of a file.

Compared with **tcpdump 4.99.5**, the version in Debian 13, in 65 of its [84 test cases](../../userland/tcpdump/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Expressions](#expressions) · [Exit status](#exit-status) · [Environment](#environment) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show the first ten packets to and from the web server of this host, with numbers in place of names.

```sh
tcpdump -n -i any -c 10 port 443
```

Write what a host sends and receives into a file, and look at the start of its connections later.

```sh
tcpdump -i eth0 -w day.pcap host 192.0.2.7
tcpdump -nr day.pcap 'tcp[tcpflags] & tcp-syn != 0'
```

Show the names that are asked for.

```sh
tcpdump -l -n -i any udp port 53 | grep 'A?'
```

Keep the last ten files of 100 million bytes.

```sh
tcpdump -i eth0 -w ring -C 100 -W 10
```

## Usage

```
tcpdump [options] [expression]
```

Take the packets that pass a network interface, or read them from a file, and print a line for each one that *expression* matches, or write them into a file. Without an expression all packets match. The expression is the language of pcap-filter(7); tcpdump makes a program for the kernel's packet filter from it, so that other packets never reach tcpdump.

It goes on until it is interrupted (SIGINT, SIGTERM, or SIGHUP), or until `-c` packets have come. Then it says on standard error how many packets it took, how many passed the filter, and how many the kernel dropped because there was no room for them. SIGUSR1 prints these counts at once, and so does SIGINFO (usually `Ctrl-T`) on macOS and FreeBSD. Under [nohup(1)](nohup.md), SIGHUP is ignored.

Taking packets needs the rights of root, or `CAP_NET_RAW` on Linux. Reading a file needs none. When root starts tcpdump, it becomes the user `tcpdump` after it has opened the interface, or `nobody` where there is no such user. `-Z` names another one. A new file of `-w` belongs to that user. One that is there already keeps its owner, and root's rights open it only by its own name: through a symbolic link, or when it has more than one name, it has to be a file that this user can write.

## Options

### Which packets

- **`-i interface`**, **`--interface=interface`**\
  Take packets from this interface. It can also be a number from the list of `-D`, and on Linux and Breenix `any`, which is all interfaces at once. Without it, tcpdump takes the first interface of that list.

- **`-D`**, **`--list-interfaces`**\
  List the interfaces, and stop.

- **`-r file`**\
  Read the packets from a file in the format of pcap or pcapng, or from standard input for `-`.

- **`-V file`**\
  Read the files whose names this file has, one on each line.

- **`-c count`**\
  Stop after so many packets.

- **`--count`**\
  Print only how many packets of a file there are. For packets from an interface the count is in the last lines on standard error.

- **`-F file`**\
  Read the expression from a file. What follows a # is a comment.

- **`-Q way`**, **`--direction=way`**\
  Take only packets that come in (`in`), only those that go out (`out`), or both (`inout`).

- **`-p`**, **`--no-promiscuous-mode`**\
  Take only what is meant for this host, and do not ask the interface for more.

- **`-s bytes`**, **`--snapshot-length=bytes`**\
  Take only so much of each packet. 0 is the default of 262144.

- **`-B KiB`**, **`--buffer-size=KiB`**\
  The size of the buffer in which packets wait for tcpdump. The default is 4096.

- **`--immediate-mode`**\
  Get each packet as soon as it arrives. Otherwise it can wait for up to a tenth of a second, which costs less when there are many.

- **`-y type`**, **`--linktype=type`**\
  Take the packets with this link type, by its name in pcap-linktype(7). With `-d`, the filter is for that type.

- **`-L`**, **`--list-data-link-types`**\
  List the link types that the interface has, and stop.

- **`-I`**, **`--monitor-mode`**\
  Take all frames of a wireless channel. No interface does that here; see [Limits](#limits).

- **`-j clock`**, **`--time-stamp-type=clock`**\
  Take the times of packets from this clock. There is one, the `host`.

- **`-J`**, **`--list-time-stamp-types`**\
  List the clocks of the interface, and stop.

- **`-O`**, **`--no-optimize`**\
  Do not optimize the program of the filter.

- **`-d`**\
  Print the program of the filter, and stop. `-dd` prints it as C, and `-ddd` as numbers.

### Writing

- **`-w file`**\
  Write the packets into a file in the format of pcap, and show nothing. With `-` they go to standard output. A name can have the conversions of strftime(3) with `-G`. A file that tcpdump reads is refused. For several files of `-V` the new one says the greatest of their snapshot lengths, or the greatest that tcpdump reads when one of them is a pipe.

- **`--print`**\
  Show the packets too. When the packets go to standard output, this and `--count` are refused, because the text would damage them.

- **`-U`**, **`--packet-buffered`**\
  Write each packet at once.

- **`-C size`**\
  Start a new file when this one has more than so many million bytes. The files after the first have a number at their names.

- **`-G seconds`**\
  Start a new file after so many seconds. With this and with `-C`, all files, the first one too, are opened with the rights of the user that root becomes, who has to be able to make files in their directory. tcpdump stops at once when it cannot open the first one. When only a later one fails, because the first one was there already or the name leads to another directory, it stops at that one.

- **`-W count`**\
  With `-C`, keep so many files, and write over the oldest one. With `-G` alone, stop after so many files.

- **`-z command`**\
  Run a command with the name of each finished file, for example `gzip`.

- **`-Z user`**, **`--relinquish-privileges=user`**\
  Become this user when root starts tcpdump. `root` keeps the rights.

### Showing

- **`-n`**\
  Print addresses and ports as numbers, and ask no name server.

- **`-N`**\
  Print only the first part of a host's name.

- **`-f`**\
  Print IPv4 addresses that are not of the interface's network as numbers. With `-i any`, and for an interface without an IPv4 address, all of them get names, and so do IPv6 addresses.

- **`-v`**, **`-vv`**, **`-vvv`**\
  Print more: the fields of the IP header, checks of the checksums, and what the protocols say in detail.

- **`-q`**\
  Print less.

- **`-e`**\
  Print the header of the link, such as Ethernet's addresses.

- **`-t`**, **`-tt`**, **`-ttt`**, **`-tttt`**, **`-ttttt`**\
  Print no time, seconds since 1970, the time since the line before, the date too, or the time since the first line.

- **`-#`**, **`--number`**\
  Number the packets.

- **`-S`**, **`--absolute-tcp-sequence-numbers`**\
  Print the sequence numbers of TCP as they are. Otherwise they count from the start of the connection.

- **`-A`**\
  Print the data as text, and with `-AA` the header of the link too.

- **`-x`**\
  Print the data in hex, and with `-xx` the header of the link too.

- **`-X`**\
  Print the data in hex and as text, and with `-XX` the header of the link too.

- **`-K`**, **`--dont-verify-checksums`**\
  Do not check the checksums. An interface that computes them itself leaves wrong ones in packets that this host sends.

- **`-T type`**\
  Take the data of the packets for `aodv`, `carp` (where the packets have the number of VRRP), `cnfp` (NetFlow), `domain`, `pgm`, `ptp`, `radius`, `resp` (Redis), `rtcp`, `rtp`, `snmp`, `someip`, `tftp`, or `vxlan`, whatever their ports. Nothing in a packet says that it is one of CARP, NetFlow, RTCP, or RTP, so these show only with this option.

- **`-E keys`**\
  Decrypt packets of IPsec's ESP, and show what is in them. *keys* is a list with commas, or `file` *name* for a file with one on each line. Each is `spi@address` `algorithm:secret`, where the number is that of the security association and the address the one that the packets go to, as in `"0x1234@192.0.2.1 aes256:0x..."`. The algorithms are des-cbc, 3des-cbc, aes128, aes192, aes256, and none, with `-hmac96` at the end when 12 bytes of a check follow the data. The check is not verified. A secret is text, or hex after 0x. A key without `spi@address` goes for all others. Other users of the host can read the arguments of a command, so a file is the better place for keys that matter. It is read before root becomes another user, so only root needs to be able to read it.

- **`-M secret`**\
  Check the digests that TCP (RFC 2385), RSVP (RFC 2747), and IS-IS (RFC 5304) make with a shared secret, and say whether they are right. RSVP and IS-IS need `-v`. A packet that was not captured whole cannot be checked. Other users of the host can read the secret while tcpdump runs.

- **`-l`**\
  Write each line at once. When tcpdump takes packets from an interface, it does that anyway as soon as none are waiting.

- **`--micro`**, **`--nano`**, **`--time-stamp-precision=precision`**\
  Print and write times in micro- or nanoseconds.

- **`-b`**\
  Print the AS numbers of BGP with a dot, as in 1.10.

- **`-a`**\
  Accepted without an effect.

- **`-m file`**\
  Say that this file of names for SNMP is ignored, as the original does without the library for it.

- **`-h`**, **`--help`**, **`--version`**\
  Print a help text or the version.

## Expressions

A word such as `host`, `net`, `port`, or `portrange` says what a name or a number is, `src` or `dst` on which side it is, and `ip`, `ip6`, `arp`, `tcp`, `udp`, `icmp`, or `ether` in which protocol. `and`, `or`, `not`, and parentheses join them. `not` binds closest, and `and` and `or` have the same precedence, from left to right. `vlan`, `mpls`, `pppoes`, and `geneve` also move what follows them behind that header. `protocol[start:size]` is a number from the packet, and can be compared with another after arithmetic. pcap-filter(7) describes all of it. Quote an expression that has characters of the shell.

## Exit status

0 when all went well, 13 when the file of `-E` cannot be opened, 15 when a secret has a wrong hex digit, and 1 otherwise.

## Environment

- **`TZ`**\
  The time zone of the times.

## Limits

- Version 1 of PIM shows as an unknown protocol, with its length. Ethernet OAM and ForCES show their bytes, version 4 of Kerberos its number, and NFS its calls and replies without their arguments. Of what has a number of ISO's, IS-IS and IP are decoded, and CLNP, ES-IS, Q.933, and PPP show their name and their bytes.
- OpenFlow is decoded as versions 1.0 and 1.3 describe it. Of 1.3, the messages about packets that come in, flows, groups, meters, and statistics show their kind and their bytes, as messages of a manufacturer do.
- The calls of AFS's services, and the names of services of DECnet and AppleTalk, are those that a comparison with the original found, because no document that we know lists them all. A number without a name shows as a number.
- `-T` has none of the types lmp, `pgm_zmtp1`, quic, rpc, vat, wb, and zmtp1. NetFlow is decoded in its versions 1, 5, and 6, and RTP without what its packets carry.
- Of protocols that few networks have, AHCP, AoE, Auto-RP, BEEP, CFM, EGP, HNCP, IGRP, LMP, LSP ping, LWAPP, MPCP, OLSR, TIPC, VQP, ZEP, and Zephyr show as the TCP, the UDP, or the bytes that they are.
- `-E` has neither Blowfish, CAST-128, nor RC3.
- `-H` (draft headers of wireless meshes) and `-u` (NFS handles) are refused.
- Packets show for the link types EN10MB, NULL, LOOP, RAW, IPV4, IPV6, PPP, `PPP_ETHER`, `PPP_SERIAL`, `C_HDLC`, `LINUX_SLL`, `LINUX_SLL2`, LTALK, `IEEE802_11`, `IEEE802_11_RADIO`, `PRISM_HEADER`, PPI, PFLOG, NFLOG, `USB_LINUX`, and `USB_LINUX_MMAPPED`. For the others, such as those of Bluetooth, there is `-w`, and `-r` with `-w`.
- `-I` is refused, because no interface is put into monitor mode. An interface that is in it already works on Linux.
- Only network interfaces are on the list of `-D`. The original also has devices of Linux for Bluetooth, netfilter, D-Bus, and USB.
- The length of a next hop of BGP says whether it is one of IPv4 or of IPv6, whatever the routes are, and an update that takes routes back is no End-of-Rib marker.
- An expression that can match no packet, such as `ip and arp`, is an error. The original finds fewer of them.
- `len`, `less`, and `greater` count the header that shows with `-i any`, as they do when the packets come from a file. The original leaves it out while it takes them.
- A filter also finds packets of PPP without the address and control fields or with a protocol of one byte, and wireless frames with four addresses. The original misses them.
- An expression does not find what a wireless frame carries, as in the original, when zeros fill up the frame's header and the radiotap header has more than one word of presence bits. The frame shows all the same without an expression.
- A packet with more than 256 headers in each other shows only so many of them.
- The sequence numbers of 262144 TCP connections are remembered. When there are more, the count of each one starts again with its next packet.

## Where it works

- **`Linux`**\
  The kernel shares a ring of memory with tcpdump. A kernel without it gives each packet through one call.

- **`macOS`**, **`FreeBSD`**\
  Packets come from the devices of bpf(4). There is no `any`, and on macOS no `-Q out`.

- **`Breenix`**\
  The kernel gives each packet through one call, and runs the filter. Packets that the network device cuts up by itself, as in a long transfer to another host, are missing. An older Breenix runs no filter, which tcpdump then does itself, and has no promiscuous mode. It gives no packets of the loopback interface and does not count those that it drops, and tcpdump says so.

## Related

[ip(8)](ip.md), [nc(1)](nc.md), [ping(8)](ping.md), [ss(8)](ss.md), [traceroute(8)](traceroute.md)

[Manual page](../../userland/man/pages/man8/tcpdump.8) · [All commands](README.md)
