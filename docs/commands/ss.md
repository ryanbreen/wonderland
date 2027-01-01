<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ss.8. Do not edit it by hand. -->

# ss

Show sockets.

Compared with **iproute2 6.15.0**, the version in Debian 13, in all of its [59 test cases](../../userland/ss/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: yes · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [States](#states) · [Expressions](#expressions) · [Environment](#environment) · [Names of sockets and processes](#names-of-sockets-and-processes) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

List the TCP ports that wait for connections, with their programs.

```sh
ss -tlnp
```

Count the sockets of each kind.

```sh
ss -s
```

## Usage

```
ss [OPTION]... [state STATE]... [exclude STATE]... [EXPRESSION]
```

Show sockets with their queues and addresses. Without an option or a filter that says otherwise, ss shows the connected sockets of every kind.

## Options

- **`-a`**, **`--all`**\
  Show sockets in every state.

- **`-l`**, **`--listening`**\
  Show listening and unconnected sockets.

- **`-B`**, **`--bound-inactive`**\
  Show TCP sockets that are bound to a port, and neither listen nor connect.

- **`-t`**, **`--tcp`**, **`-u`**, **`--udp`**, **`-w`**, **`--raw`**\
  Show TCP, UDP, or raw sockets. Options that choose sockets add up.

- **`-x`**, **`--unix`**, **`-0`**, **`--packet`**\
  Show Unix or packet sockets.

- **`-S`**, **`--sctp`**, **`-M`**, **`--mptcp`**, **`-d`**, **`--dccp`**\
  Show SCTP, MPTCP, or DCCP sockets. A kernel without one of them has none to show. The associations of an SCTP socket hang from it in the rows below, with the states of an association.

- **`--vsock`**\
  Show the vsock(7) sockets between virtual machines and their hosts. The address is a context number, and \* is any.

- **`-4`**, **`--ipv4`**, **`-6`**, **`--ipv6`**\
  Show the sockets of one IP version.

- **`-f`**, **`--family=FAMILY`**\
  Show inet, inet6, unix, link, netlink, or vsock sockets.

- **`-A`**, **`--query=KIND,...`**, **`--socket=KIND,...`**\
  Show these kinds, less those after an exclamation mark: all, inet, tcp, udp, raw, mptcp, sctp, dccp, unix, `unix_stream`, `unix_dgram`, `unix_seqpacket`, packet, `packet_raw`, `packet_dgram`, netlink, vsock, `vsock_stream`, and `vsock_dgram`.

- **`-F`**, **`--filter=FILE`**\
  Read an expression from FILE, or from the input for `-`. A socket must also pass the one on the command line. A second FILE is an error with status 255.

- **`-n`**, **`--numeric`**\
  Show numbers in place of the names of services, and exact rates.

- **`-r`**, **`--resolve`**\
  Show the names of hosts in place of addresses. Names come from hosts(5), or from a name server, which has two seconds for each address. After ten seconds of waiting in vain, the other addresses stay numbers for the rest of that minute. A name is kept for a minute.

- **`-o`**, **`--options`**\
  Show the timer of each socket: its name, the time left, and its retransmissions.

- **`-e`**, **`--extended`**\
  Show the user, inode, cookie, mark, and control group, and the timer. For a packet socket, show its version, copy threshold, flags, rings, and fanout group.

- **`-m`**, **`--memory`**\
  Show the memory that each socket uses, and its limits.

- **`-i`**, **`--info`**\
  Show the state of each TCP connection, such as its congestion control, round trip time, window, and rates. For SCTP and MPTCP, show the state that the kernel keeps of those, and with `-i` or `-m` the addresses of both ends of SCTP.

- **`-p`**, **`--processes`**\
  Show the processes that hold each socket, and their descriptors. Those of other users need privileges.

- **`-T`**, **`--threads`**\
  With `-p`, show the threads of each process too.

- **`-b`**, **`--bpf`**\
  Show the filter of each packet socket: the code, both jumps, and the value of each of its instructions. Show timers too. Only administrators see filters.

- **`--tos`**\
  Show the type of service, the traffic class, and the class of each socket.

- **`--cgroup`**\
  Show the control group.

- **`--inet-sockopt`**\
  Show the options that are set on each Internet socket.

- **`-s`**, **`--summary`**\
  Count the sockets. With an option that chooses sockets, show those too.

- **`-E`**, **`--events`**\
  Show each TCP or UDP socket as it closes, until something ends ss. The states that options name play no part. A line on standard error says when the kernel closed sockets faster than ss could read.

- **`-K`**, **`--kill`**\
  Close the sockets, and show those that the kernel closed. A raw socket is closed only in a state that was asked for, or, with `-w` and no state, in any. It must be built with `CONFIG_INET_DIAG_DESTROY`, and the user must be an administrator. Sockets that it cannot close are passed over. When it refuses for another reason, ss says why, closes no more, and exits with status 1. Without a filter, or with an empty one, this closes every connection, the one of a remote login too.

- **`-D`**, **`--diag=FILE`**\
  Write the messages of sock\_diag(7) about the TCP sockets that pass the filter to FILE, or to standard output for a hyphen, and show nothing.

- **`-N`**, **`--net=NAME`**\
  Show the sockets of the network namespace that ip-netns(8) calls NAME.

- **`-Z`**, **`--context`**, **`-z`**, **`--contexts`**\
  Show the security contexts of processes, or of sockets too. See [Limits](#limits).

- **`-H`**, **`--no-header`**\
  Leave the headings out.

- **`-Q`**, **`--no-queues`**\
  Leave the queues out.

- **`-O`**, **`--oneline`**\
  Keep the details of a socket on its line.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Show the help or the version.

## States

The states are established, syn-sent, syn-recv, fin-wait-1, fin-wait-2, time-wait, closed (or unconnected), close-wait, last-ack, listening, closing, and bound-inactive. The groups all, connected (all but listening and closed), synchronized (connected, less syn-sent), bucket (syn-recv and time-wait), and big (all but bucket) name several states. Repeated filters add up, and exclude takes states away. When a single state is left, the State column is left out. An unknown state name is an error with status 255.

## Expressions

An expression joins tests with and, or, not (or !), and parentheses. A test beside another needs both. Quote the parentheses from the shell. The tests are

- **`src HOST[:PORT]`**, **`dst HOST[:PORT]`**\
  The address of this end or of the other. HOST is an address, a prefix such as 127.0.0.0/8, a name, an IPv6 address in brackets, or \* for any. A name stands for its first address of the version that inet: or inet6: gives, or else `-4` or `-6`, or else for its first IPv4 address, or its first IPv6 address when it has no other. A prefix unix:, link:, netlink:, vsock:, inet:, or inet6: names the family. For a Unix socket HOST is a path, which may hold the wildcards of glob(7).

- **`sport OP :PORT`**, **`dport OP :PORT`**\
  The port of this end or of the other. OP is =, !=, \<, >, \<=, >=, or eq, ne, lt, gt, le, or ge. PORT is a number or a name from services(5) for a chosen protocol, with or without its colon. A port that is neither is an error with status 1.

- **`dev OP DEVICE`**\
  The interface that a socket is bound to. OP is = or !=.

- **`fwmark OP MARK[/MASK]`**\
  The mark of a socket. OP is = or !=.

- **`autobound`**\
  The kernel chose the port, or the name of a Unix socket, which may have none. A port must be in the range of `ip_local_port_range` in ip(7) too, because the kernel takes the port of a connection that a listener accepted for its own.

- **`cgroup OP PATH`**\
  The control group whose directory is PATH. OP is = or !=.

## Environment

- **`COLUMNS`**\
  The width that the columns share out when standard output is no terminal. A terminal says its own. Without either, each column is as wide as what it holds.

## Names of sockets and processes

Any user can choose the name of a Unix socket, or of a process. A question mark stands for each control character in it, and for each byte that is no UTF-8, because a terminal obeys them. Where ss reads proc(5), a newline splits the row of a socket. ss passes over the rest of the name, says so on standard error, and shows the other sockets. A rest that looks like a row is shown as one there, so a socket may be made up.

## Limits

These options are left out: `--tipc`, `--tipcinfo`, `--xdp`, `--bpf-maps`, and `--bpf-map-id`. So are the kinds tipc and xdp of `-A` and `-f`.

`-Z` and `-z` are refused: with the words of the original on a system without SELinux, and as not supported on one with it.

`-K` shows only sockets that the kernel closed. The original shows Unix and vsock sockets too, which it cannot close. The tests src, dst, sport, and dport apply to vsock sockets, where the original passes over most of them, and `-D` heeds the filter. `-E` takes neither `-K` nor autobound.

Asked to close a raw socket, the kernel closes the first one with the same protocol that fits, which can be another one that is bound to less. `-K` names a socket for which that can happen, leaves it open, and exits with status 1. The original closes the wrong one.

The kernel lists raw sockets in every state, whatever the states asked for, and so do ss and the original.

Where the kernel lists raw sockets over sock\_diag(7), their Netid is icmp6, tcp, udp, dccp, or sctp by their protocol, and ??? for any other, as with the original. Elsewhere it is raw.

exclude syn-recv, exclude bucket, and state big leave out every connection in the state SYN-RECV, so `-K` spares it. The original lists it all the same.

## Where it works

On Linux and Breenix ss asks the kernel over sock\_diag(7). Packet and netlink sockets come from proc(5). Breenix has no SCTP, MPTCP, DCCP, or vsock sockets. It does not tell the control group of a socket, which `--cgroup` leaves out there, and `-E` is an error. Nor does it list a TCP socket that is bound, and neither listens nor is connected, for `-B`.

The `sock_diag` of an older Breenix lists TCP sockets alone, and ss reads the tables of proc(5) for every other kind but raw and packet sockets, of which there are none. Neither holds the details that `-m`, `--tos`, `--cgroup`, and `--inet-sockopt` show, or the other end of a Unix socket, and ss leaves those out or shows 0. `-K` and autobound are errors there. A still older one has the tables alone: there the queue of a listening socket shows as 0, what `-i` shows is left out, and `-D` is an error too.

On FreeBSD ss reads the TCP, UDP, and Unix sockets with sysctl(3), and leaves out raw and packet sockets, what `-i` shows, and the details that an older Breenix lacks. The number after ino: is not an inode there, but it is the same for a socket wherever ss, [lsof(8)](lsof.md), and [fuser(1)](fuser.md) show it. A newline in the path of a Unix socket shows as \\012. macOS has neither, so ss is not supported there: it says so and exits with status 1.

## Related

[ip(8)](ip.md), [netstat(8)](netstat.md), services(5)

[Manual page](../../userland/man/pages/man8/ss.8) · [All commands](README.md)
