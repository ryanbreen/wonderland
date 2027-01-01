<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/netstat.8. Do not edit it by hand. -->

# netstat

Show sockets, routes, interfaces, groups, and protocol counters.

Compared with **net-tools 2.10**, the version in Debian 13, in all of its [69 test cases](../../userland/netstat/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Names](#names) · [Files](#files) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

List the TCP and UDP ports that wait for others, with their programs.

```sh
netstat -tulnp
```

## Usage

```
netstat [-vWnNceopal] [-t] [-u] [-U] [-S] [-w] [-x] [-4] [-6] [-A FAMILY]
netstat -r [-nvecFC] [-4] [-6] [-A FAMILY]
netstat -i [-aec]
netstat -g [-nc] [-4] [-6]
netstat -s [-tuUwS] [-6]
```

Without an option, list the sockets that are connected, of the Internet and of the host itself (unix(7)). [ss(8)](ss.md) shows more of each socket, and [ip(8)](ip.md) more of the network.

## Options

### What to show

Only one of `-r`, `-i`, and `-s` can be given.

- **`-r`**, **`--route`**\
  The routes, as [route(8)](route.md) lists them with `-e`. Here `-e` shows the metric and the uses, and `-ee` all columns.

- **`-i`**, **`--interfaces`**\
  The interfaces that are up, with a line of counters for each. `-a` includes those that are down, and `-e` shows them as [ifconfig(8)](ifconfig.md) does.

- **`-g`**, **`--groups`**\
  The multicast groups that each interface listens to.

- **`-s`**, **`--statistics`**\
  The counters of each protocol. `-t`, `-u`, `-w`, and `-S` leave out the counters of the other protocols, where `-w` stands for IP and ICMP. A counter without a description goes by the kernel's name for it, and is left out at zero. `-6` shows the counters of IPv6. TCP has the same for both.

### Which sockets

- **`-t`**, **`--tcp`**, **`-u`**, **`--udp`**, **`-U`**, **`--udplite`**, **`-w`**, **`--raw`**\
  Those of a protocol.

- **`-S`**, **`--sctp`**\
  Those of SCTP, of IPv4 and IPv6. A socket with several addresses has a row for each further one. The ports are shown as numbers, and the state is that of the socket: an association that is still being set up shows CLOSE. As in the original, the kernel's table counts as one of IPv4, so `-6` hides it, and there is no timer to show.

- **`-x`**, **`--unix`**\
  Those of the host itself.

- **`-4`**, **`--inet`**, **`--ip`**, **`--tcpip`**, **`-6`**, **`--inet6`**\
  Those of IPv4 or IPv6.

- **`-A FAMILY[,FAMILY]`**, **`--protocol=FAMILY[,FAMILY]`**\
  Those of these families: inet, inet6, or unix.

- **`-a`**, **`--all`**\
  Those that are connected, and those that are not.

- **`-l`**, **`--listening`**\
  Only those that wait for a connection, or that have no other end.

### How to show them

- **`-n`**, **`--numeric`**\
  Show hosts, ports, and users as numbers. `--numeric-hosts`, `--numeric-ports`, and `--numeric-users` do so for one of them. For SCTP, each of them shows hosts as numbers, and so does `-N`.

- **`-p`**, **`--programs`**\
  Add the number of the process that has the socket, and its program. When more than one has it, the lowest number is shown. Only root sees those of all users.

- **`-e`**, **`--extend`**\
  Add the user and the inode.

- **`-o`**, **`--timers`**\
  Add the timer: its kind, the seconds that it has left, the packets sent again, and the probes without an answer.

- **`-W`**, **`--wide`**\
  Show an address in full, where it is otherwise cut to fit its column.

- **`-c`**, **`--continuous`**\
  Show the same again each second, until it is stopped. `-s` is shown once.

- **`-v`**, **`--verbose`**\
  Say also which families and protocols the kernel does not have.

- **`-F`**, **`--fib`**, **`-C`**, **`--cache`**\
  With `-r`, show the routes, or the cache of them, which Linux keeps empty for IPv4.

- **`-N`**, **`--symbolic`**\
  Accepted. It shows the hosts of SCTP sockets as numbers, and changes nothing else.

- **`-V`**, **`--version`**, **`-h`**, **`--help`**\
  Show the version, or a short help.

## Names

The name of an address comes from `/etc/hosts`, then from a name server, which has two seconds for each address. After ten seconds of waiting in vain, the other addresses stay numbers for the rest of that minute. A name is kept for a minute. The names of networks, ports, raw protocols, and users come from the files below.

## Files

- **`/proc/net`**\
  The tables of the kernel.

- **`/proc/PID/fd`**\
  The sockets of a process.

- **`/etc/hosts`**, **`/etc/networks`**, **`/etc/services`**, **`/etc/protocols`**, **`/etc/passwd`**\
  The names.

## Exit status

0 for success, 1 for something that cannot be read or is not supported, and 3 for wrong options. As in the net-tools netstat, a missing table of counters is reported and is no failure.

## Limits

These are refused: `-M` and `--masquerade`, whose table Linux no longer has, `-Z` and `--context`, which say so when the kernel has no SELinux, and the sockets of Bluetooth (`-2`, `--l2cap`, `-f`, `--rfcomm`, and `--bluetooth`). So are the families ax25, netrom, rose, ipx, and x25. The family ddp, also `--ddp` and `--appletalk`, is accepted and shows nothing.

The net-tools netstat takes `--tcpip` for a family that it does not know. Here it is another name for inet, as it is after `-A`.

Any user can choose the name of a socket of the host and the first word of a program. A control character in them, and a byte that is not UTF-8, is shown as a question mark, where the net-tools netstat sends it to the terminal. A name with a space is shown whole, where that netstat cuts it at the space. A newline in the name of a socket splits its row in the kernel's table. netstat warns of the rest of the name, passes over it, and shows the other sockets. It asks sock\_diag(7) which names have a newline. Where the kernel has none, a rest that looks like a row is shown as one, so a socket in this list may be made up.

## Where it works

On Linux and Breenix the tables come from procfs, and the addresses of interfaces from the kernel's interface requests. An older Breenix has no table of raw sockets, and `-w` shows none there. macOS has neither, so a live read there fails with "network configuration is not supported on this host".

FreeBSD tells of the sockets of TCP, of UDP, and of the host itself, and `-p` works for your own processes, or for all as root. The number in the column I-Node is the kernel's own for the socket.

`-i` and `-r` have the interfaces and the routes of FreeBSD's kernel, which any user may see. A route there has no metric, reference count, or window, and these show as 0. `-s` shows the counters that both systems keep. Those that only one has are left out, and the system's `/usr/bin/netstat` has the rest. `-s` with `-6`, `-i` with `-e`, `-r` with `-C`, `-g`, and `-o` are not supported there.

## Related

[ss(8)](ss.md), [ip(8)](ip.md), [route(8)](route.md), [ifconfig(8)](ifconfig.md), proc\_pid\_net(5)

[Manual page](../../userland/man/pages/man8/netstat.8) · [All commands](README.md)
