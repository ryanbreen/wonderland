# tcpdump cases

The reference is tcpdump 4.99.5 with libpcap 1.10.5 from Debian 13
([tcpdump(8)](https://www.tcpdump.org/manpages/tcpdump.1.html) and
[pcap-filter(7)](https://www.tcpdump.org/manpages/pcap-filter.7.html)). The cases read files,
because a capture has no other packets than what its host sends, and each run would have
different ones. The table lists what holds which part.

| Cases | What they hold |
| --- | --- |
| `read`, `names`, `verbose`, `quiet`, `numbers`, `any*` | The lines for real connections: HTTP, TLS, DNS, syslog, pings, and refused ports |
| `kinds`, `very-verbose` | One packet of each kind that has a decoder, and damaged ones |
| `protocols`, `protocols-verbose` | A few packets of each protocol of routers, tunnels, key exchanges, and telephone networks, and of Redis and telnet |
| `more`, `more-verbose`, `localtalk` | A few packets of AppleTalk, Babel, DECnet, DTP, EIGRP, IPX, IS-IS, LISP, Mobile IP, OpenFlow, PGM, PTP, RSVP, Rx, and sFlow |
| `apps`, `apps-verbose` | AODV, BFD, MSDP, NSH, PPTP, RPKI-RTR, SOME/IP, and VXLAN-GPE at their ports |
| `sound*`, `redundancy` | RTP, RTCP, and CARP with `-T` |
| `flows` | NetFlow with `-T`, written by hand from Cisco's tables of versions 1, 5, and 6 |
| `link-*`, `usb*` | Link types with a header of their own: PPP and HDLC on serial lines, pf(4), netfilter, PPI, Prism, and USB |
| `digest-other` | `-M` with a secret that is not the right one for every segment; `more-verbose` has the right one |
| `decrypt` | ESP with the keys of `-E` |
| `seconds`, `since-*`, `dates`, `no-times`, `count-lines` | The times and the numbers before the lines |
| `text`, `hex*` | The bytes of the packets |
| `syn-fin`, `http-get`, `ports`, `nets`, `vlan`, `ether`, `not-tcp`, `filter-*` | Filters |
| `program*`, `reject` | The programs of filters, and one that nothing can match |
| `pcapng`, `nanoseconds`, `radio`, `stdin`, `list`, `cut-off` | Kinds of files, and one that ends too early |
| `odd-packets` | A bad pointer in an option, a name that pointers make too long, a length that is too great, and a header in another of its kind |
| `write*` | The files that tcpdump writes, byte by byte |
| `write-turned`, `write-same`, `write-text` | Written by hand, where the reference damages the packets: a file from a machine of the other byte order, a file that is read and written, and text between packets |
| `no-*`, `bad-*` | Mistakes |

The packets are our own. `day.pcap` and `any.pcap` are traffic of a container with itself, and
`kinds.pcap`, `radio.pcap`, and the small files come from a generator that follows the RFCs. So do
`protocols.pcap`, `secret.pcap`, `more.pcap`, `localtalk.pcap`, and those of `apps.json`, which the unit test that damages packets at random takes too. The
interface of `any.pcap` has number 7777, so that no host knows its name.

Root gives up its rights when it starts tcpdump, which a capture container refuses. So every case
sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, and runs as an ordinary account. `hosts.tsv` says the
same for a replay. `names` and `ports` read the host's `/etc/hosts` and `/etc/services`.

Taking packets from an interface has no case here. It was compared with the reference in a
container of its own, on a pair of veth(4) interfaces with a VLAN.
