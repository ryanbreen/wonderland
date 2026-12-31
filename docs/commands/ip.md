<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ip.8. Do not edit it by hand. -->

# ip

Show, watch, and change addresses, links, routes, neighbours, rules, next hops, tunnel devices, and network namespaces.

Compared with **iproute2 6.15.0**, the version in Debian 13, in all of its [188 test cases](../../userland/ip/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **What's missing:** MACsec, MPTCP, and L2TP. Making tunnels other than GENEVE and VXLAN. [Limits](#limits) and [Differences](#differences) have more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Addresses](#addresses) · [Links](#links) · [Kinds of link](#kinds-of-link) · [Routes](#routes) · [Encapsulation](#encapsulation) · [Next hops](#next-hops) · [Neighbours](#neighbours) · [Rules](#rules) · [Neighbour tables](#neighbour-tables) · [IPv6 tokens](#ipv6-tokens) · [TCP metrics](#tcp-metrics) · [Statistics of links](#statistics-of-links) · [Monitor](#monitor) · [Multicast addresses](#multicast-addresses) · [Multicast routes](#multicast-routes) · [Tunnel devices](#tunnel-devices) · [VRF devices](#vrf-devices) · [IPsec](#ipsec) · [Settings of protocols](#settings-of-protocols) · [Network namespaces](#network-namespaces) · [Exit status](#exit-status) · [Files](#files) · [Limits](#limits) · [Differences](#differences) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show the addresses of every device in a short form.

```sh
ip -br address
```

Turn a device on, and give it an address.

```sh
ip link set eth0 up
ip address add 192.0.2.10/24 dev eth0
```

Send what is for other networks through a router.

```sh
ip route add default via 192.0.2.1
```

Ask which way a packet to an address takes.

```sh
ip route get 198.51.100.7
```

Protect all that goes between two hosts, seen from the first one, with keys from a file that only root can read. The file has a line for each direction, such as "xfrm state add src 192.0.2.1 dst 192.0.2.2 proto esp spi 0x1001 reqid 1 mode transport aead rfc4106(gcm(aes)) 0xKEY 128".

```sh
ip -batch /etc/ipsec.keys
ip xfrm policy add src 192.0.2.1 dst 192.0.2.2 dir out \
    tmpl proto esp reqid 1 mode transport
ip xfrm policy add src 192.0.2.2 dst 192.0.2.1 dir in \
    tmpl proto esp reqid 1 mode transport
```

## Usage

```
ip [OPTION]... OBJECT [COMMAND [ARGUMENT]...]
ip [-force] -batch FILE
```

OBJECT is address, addrlabel, link, maddress, monitor, mroute, mrule, neigh, netconf, netns, nexthop, ntable, route, rule, stats, `tcp_metrics`, token, tuntap, vrf, or xfrm. It and its command may be cut short, as in "ip a" and "ip r s". Without a command, ip shows the object, but xfrm needs state, policy, or monitor, and with the command help, the arguments that the object takes, with exit status 255. The words that choose routes, rules, and neighbors may be cut short too, as in "ip r s t all", and so may many of the ones that describe a new one, and types such as blackhole. A device may be named with a label, as in eth0:1, which stands for eth0. link show alone refuses that.

## Options

Each option may start with one dash or two.

- **`-4`**, **`-6`**, **`-0`**, **`-B`**\
  Use IPv4, IPv6, link addresses, or bridges only.

- **`-f`**, **`-family FAMILY`**\
  Use inet, inet6, link, bridge, or mpls.

- **`-M`**\
  Use MPLS only, whose routes take a label to a next hop. link, route, netns, netconf, monitor, and vrf know it.

- **`-s`**, **`-statistics`**\
  Show counters. Give it twice for each kind of error. With flush, report the rounds.

- **`-d`**, **`-details`**\
  Show the settings that are usually left out.

- **`-h`**, **`-human`**, **`-human-readable`**\
  Print counters with units.

- **`-iec`**\
  Print units as powers of 1024.

- **`-br`**, **`-brief`**\
  Print a short row for each address or link.

- **`-o`**, **`-oneline`**\
  Print each record on one line, with a backslash where a line would end.

- **`-j`**, **`-json`**\
  Print JSON. It takes precedence over color.

- **`-p`**, **`-pretty`**\
  Indent the JSON.

- **`-c[=WHEN]`**, **`-color[=WHEN]`**\
  Print names and addresses in color. WHEN is always (the default), auto, or never. Without this option, output has colors on a terminal, unless the variable `NO_COLOR` is set and not empty. When COLORFGBG says that the background is dark, the colors are bright.

- **`-r`**, **`-resolve`**\
  Print the names of hosts in place of addresses. Names come from hosts(5), or from a name server, which has two seconds for each address. After ten seconds of waiting in vain, the other addresses stay numbers for the rest of that minute. A name is kept for a minute. A network, the source address that a route prefers, and the addresses of a rule stay numbers, as in the original.

- **`-N`**, **`-Numeric`**\
  Print numbers in place of the names of protocols, VLAN protocols among them, scopes, and tables.

- **`-echo`**\
  Print what the kernel recorded for a change: links that are added or deleted, and changes of addresses, routes, rules, and next hops. Other changes print nothing, and link set with `-j` an empty object.

- **`-l`**, **`-loops COUNT`**\
  Flush in at most COUNT rounds. 0 sets no limit. The default is 10.

- **`-b`**, **`-batch FILE`**\
  Run a command from each line of FILE, or of standard input for `-`. A line may end in a backslash to continue, and # starts a comment. A command that fails ends the run. The options before the object belong before `-b`, not in a line. After a restore or showdump in a batch, the rest of the batch is the saved file. A quote without its end is an error that ends the run, also with `-force`.

- **`-force`**\
  Go on after a command of a batch fails. The exit status is still 1. A command with a malformed word ends the batch all the same.

- **`-n`**, **`-netns NAME`**\
  Work in the network namespace NAME, with its files of `/etc/netns/NAME`. This has the effect of "ip netns exec NAME ip" without another process.

- **`-a`**, **`-all`**\
  Let netns delete and netns exec work on every namespace that has a name. Other commands ignore it.

- **`-t`**, **`-timestamp`**\
  Print the time on a line before each row of monitor, in the time zone of TZ.

- **`-ts`**, **`-tshort`**\
  Print the time in brackets at the start of each row of monitor.

- **`-V`**, **`-Version`**\
  Print the version.

`-rc` SIZE is accepted. It has nothing to change here, because buffers grow as needed.

## Addresses

- **`address show [[dev] IFACE] [scope SCOPE] [to PREFIX] [label PATTERN] [proto PROTO] [master DEVICE | nomaster] [type KIND] [up] [FLAG]`**\
  FLAG is primary, secondary, temporary, permanent, dynamic, tentative, deprecated, dadfailed, mngtmpaddr, home, nodad, optimistic, noprefixroute, or autojoin. A dash before a flag selects the addresses without it.

- **`address add|change|replace ADDRESS[/LENGTH] dev IFACE [peer ADDRESS] [broadcast ADDRESS] [anycast ADDRESS] [label NAME] [scope SCOPE] [metric N] [proto PROTO] [valid_lft SECONDS] [preferred_lft SECONDS] [FLAG]`**\
  broadcast + and broadcast `-` set and clear the host bits of the prefix. The lifetimes are seconds or forever. FLAG is home, mngtmpaddr, nodad, optimistic, noprefixroute, or autojoin.

- **`address del ADDRESS[/LENGTH] dev IFACE`**\
  Delete an address.

- **`address flush [the words of show]`**\
  Delete every address that show would list.

- **`address save [the words of show]`**\
  Write the addresses that show would list to standard output, in a form for restore, showdump, and the original program. It is not text, so ip refuses to write it to a terminal.

- **`address restore`**\
  Add the addresses of such a file, from standard input. One that the kernel refuses is reported, and the rest are still added. The file has the numbers of devices, and not their names, so restore gives an address to the device that has the number now. restore takes no filter. When the kernel refuses something that is not there already, the exit status is 255, or 2 for routes and rules.

- **`address showdump`**\
  Show such a file. if3 stands for device 3.

## Links

- **`link show [[dev] IFACE | group GROUP] [up] [master DEVICE | nomaster] [vrf VRF] [type KIND] [novf]`**\
  List links. With `-d`, each comes with the settings of its kind. `KIND_slave`, such as `bond_slave`, selects the ports of that kind. A device that is split into virtual functions (SR-IOV) has a row for each of them, and `-s` adds what they counted. novf leaves these out.

- **`link set [dev] IFACE [SETTING]...`**\
  SETTING is up, down, name NAME, alias TEXT, address LLADDR, broadcast LLADDR, mtu N, txqueuelen N, group GROUP, master DEVICE, nomaster, vrf VRF, netns PID, netns NAME, link-netns NAME, link-netnsid NUMBER, addrgenmode MODE, mode default or dormant, state STATE, parentdev DEVICE, xdp off, xdpgeneric off, xdpdrv off, xdpoffload off, `protodown_reason` N on or off, or one of these with on or off: arp, dynamic, multicast, allmulticast, promisc, trailers, carrier, and protodown. The offload limits are `gso_max_size`, `gso_max_segs`, `gro_max_size`, `gso_ipv4_max_size`, and `gro_ipv4_max_size`. index N gives the link another number in the namespace that netns moves it to. netns PID needs a `/proc` that shows the process. The first letters are enough for address, addrgenmode, alias, broadcast, dynamic, master, nomaster, numrxqueues, numtxqueues, txqueuelen, and type.

- **`link set [dev] IFACE vf N FUNCTION...`**\
  Change virtual function N of a device, before a virtual machine or a container gets it. FUNCTION is one or more of mac LLADDR, vlan ID \[qos N] \[proto PROTO], rate N, `max_tx_rate` N, `min_tx_rate` N, state auto, enable, or disable, `node_guid` GUID, `port_guid` GUID, and spoofchk, `query_rss`, or trust with on or off. vlan 0 takes the VLAN away, PROTO is 802.1Q or 802.1ad, the rates are in Mbit/s, and 0 sets no limit. rate is the older form of `max_tx_rate`. Another vf N in the same command changes another function.

- **`link set [dev] IFACE [SETTING]... type KIND [ARGUMENT]...`**\
  Change the settings of a kind of link. KIND is the kind that the link has, or, for one that is a port of a bridge or bond, `bridge_slave` or `bond_slave`.

- **`link add [link DEVICE] [name] NAME [SETTING]... [index N] [numtxqueues N] [numrxqueues N] type KIND [ARGUMENT]...`**\
  Add a virtual link. bond, bridge, dummy, geneve, hsr, ifb, ipvlan, ipvtap, macvlan, macvtap, netkit, nlmon, vcan, veth, vlan, vrf, vxcan, vxlan, and xfrm are kinds of link, and [Kinds of link](#kinds-of-link) has their arguments.

- **`link delete {[dev] IFACE | group GROUP} [type KIND [ARGUMENT]...]`**\
  Delete a link, or a group of links. The arguments are read and change nothing.

- **`link help [KIND]`**\
  Print the usage, or the arguments of a kind of link.

- **`link property add|del dev IFACE [altname NAME]...`**\
  Give a link other names, or take them away.

- **`link xstats type bridge|bridge_slave|bond|bond_slave [igmp|stp] [dev IFACE]`**\
  Show what bridges, bonds, or their ports count beyond the usual: the multicast messages, the messages of the spanning tree, and those of 802.3ad. The numbers are those of ip stats.

- **`link afstats [dev IFACE]`**\
  Show the packets of MPLS that each link took and sent.

## Kinds of link

A switch is on or off, or 0 or 1. The kernel checks the numbers, and refuses the ones that it cannot use.

- **`bridge`**\
  Times are in hundredths of a second: `forward_delay`, `hello_time`, `max_age`, `ageing_time`, `mcast_last_member_interval`, `mcast_membership_interval`, `mcast_querier_interval`, `mcast_query_interval`, `mcast_query_response_interval`, and `mcast_startup_query_interval`. The other numbers are `stp_state`, priority, `vlan_filtering`, `vlan_default_pvid`, `vlan_stats_enabled`, `vlan_stats_per_port`, `fdb_max_learned`, `mcast_snooping`, `mcast_router`, `mcast_query_use_ifaddr`, `mcast_querier`, `mcast_hash_elasticity`, `mcast_hash_max`, `mcast_last_member_count`, `mcast_startup_query_count`, `mcast_stats_enabled`, `mcast_igmp_version`, `mcast_mld_version`, `nf_call_iptables`, `nf_call_ip6tables`, and `nf_call_arptables`. The switches are `no_linklocal_learn`, `mcast_vlan_snooping`, and `mst_enabled`. `vlan_protocol` is 802.1Q or 802.1ad, `group_fwd_mask` is a mask, `group_address` is a hardware address, and `fdb_flush` forgets the addresses that the bridge learned.

- **`bridge_slave`**\
  The numbers are state, priority, cost, `mcast_router`, and `backup_nhid`. The switches are hairpin, guard, `root_block`, fastleave, learning, flood, `proxy_arp`, `proxy_arp_wifi`, `mcast_fast_leave`, `mcast_flood`, `bcast_flood`, `mcast_to_unicast`, `neigh_suppress`, `neigh_vlan_suppress`, `vlan_tunnel`, isolated, locked, and mab. `group_fwd_mask` is a mask, `backup_port` IFACE and `nobackup_port` choose the port that stands in for this one, and `fdb_flush` forgets its addresses.

- **`bond`**\
  mode is balance-rr, active-backup, balance-xor, broadcast, 802.3ad, balance-tlb, or balance-alb. The numbers are miimon, updelay, downdelay, `peer_notify_delay`, `use_carrier`, `arp_interval`, `arp_missed_max`, `resend_igmp`, `num_grat_arp`, `num_unsol_na`, `all_slaves_active`, `min_links`, `lp_interval`, `packets_per_slave`, `ad_actor_sys_prio`, `ad_user_port_key`, and `tlb_dynamic_lb`. `arp_ip_target` and `ns_ip6_target` are up to 16 addresses with commas between them. `arp_validate` is none, active, backup, all, filter, `filter_active`, or `filter_backup`, and `arp_all_targets` is any or all. `active_slave`, `clear_active_slave`, and primary choose the port, `primary_reselect` is always, better, or failure, and `fail_over_mac` is none, active, or follow. `xmit_hash_policy` is layer2, layer3+4, layer2+3, encap2+3, encap3+4, or vlan+srcmac. For 802.3ad, `lacp_active` and `coupled_control` are on or off, `lacp_rate` is slow or fast, `ad_select` is stable, bandwidth, or count, and `ad_actor_system` is a hardware address.

- **`bond_slave`**\
  `queue_id` and prio are numbers.

- **`geneve`**\
  id is the number of the network, or external leaves it to each packet. remote is the address of the other end, and dstport its port. ttl is a number, auto, or inherit. tos is a number, a name, or inherit. df is set, unset, or inherit. flowlabel is a number. innerprotoinherit carries packets without an Ethernet header. udpcsum, udp6zerocsumtx, and udp6zerocsumrx turn a part on, and off with no before the word. link set needs id and remote again, and changes ttl, tos, df, and flowlabel.

- **`hsr`**\
  slave1 and slave2 are the two devices of the ring, and interlink the one that leads to hosts without a ring of their own. supervision is the last byte of the address that the ring is watched by. version is 0 or 1, and proto is 0 for HSR or 1 for PRP.

- **`ipvlan`**, **`ipvtap`**\
  mode is l2, l3, or l3s. bridge, private, and vepa say how the links of one device reach each other.

- **`macvlan`**, **`macvtap`**\
  mode is private, vepa, bridge, passthru, or source. flag is nopromisc, nodst, or null. bcqueuelen and bclim are numbers. For the source mode, macaddr add LLADDR, macaddr del LLADDR, macaddr set \[LLADDR]..., and macaddr flush change the addresses that the link takes.

- **`netkit`**\
  mode is l3 (the default) or l2. forward or blackhole says what happens to a packet that no program decides on. scrub is default or none, which keeps the mark and the priority of a packet. After peer, these two are for the other end, and \[name] NAME \[SETTING]... follow. link set changes forward and blackhole alone.

- **`veth`**, **`vxcan`**\
  peer \[name] NAME \[SETTING]... is the other end.

- **`vlan`**\
  id is the number of the VLAN, and protocol is 802.1Q or 802.1ad. The switches are `reorder_hdr`, gvrp, mvrp, `loose_binding`, and `bridge_binding`. ingress-qos-map and egress-qos-map take FROM:TO pairs.

- **`vrf`**\
  table is the routing table for the links whose master this one is. [VRF devices](#vrf-devices) has more.

- **`vxlan`**\
  id is the number of the network, or external leaves it to each packet. remote, group, and local are addresses, dev is the device under the link, and dstport N and srcport FIRST LAST are ports. ttl is a number, auto, or inherit. tos is a number, a name, or inherit. df is set, unset, or inherit. flowlabel and `reserved_bits` are numbers. ageing is in seconds, or none, and maxaddress is a number, or unlimited. gbp and gpe name the extensions. learning, proxy, rsc, l2miss, l3miss, udpcsum, udp6zerocsumtx, udp6zerocsumrx, remcsumtx, remcsumrx, localbypass, and vnifilter turn a part on, and off with no before the word.

- **`xfrm`**\
  `if_id` is the number that the IPsec policies and states of this link have, and dev the device under it. external leaves both to each packet.

## Routes

- **`route show [[to] [root | match | exact] PREFIX] [dev IFACE] [via [FAMILY] PREFIX] [src PREFIX] [from [root | match | exact] PREFIX] [table TABLE] [proto PROTO] [type TYPE] [scope SCOPE] [metric N] [tos TOS] [realms REALMS] [mark N] [vrf VRF]`**\
  List routes. nhid N says that a route uses the next hop with this number.  root PREFIX selects the routes within PREFIX, match the ones that hold it, and exact only its own, which is the default. TABLE is a name, a number, all, or cache, which selects the routes that the kernel cached. via compares the gateway of the route itself, not the gateways of its next hops. FAMILY is inet or inet6. A PREFIX selects only routes of its own IP version, even ::/0. For via, that is the version of the gateway when the route has one, and otherwise that of the route. `-6` limits the destinations to IPv6, and the IPv6 routes of one table need it. REALMS is FROM/TO, FROM/ for any TO, or TO alone. vrf selects the table of a VRF, without the local and broadcast routes that the kernel keeps there. A later type or table takes its place. mark N lists nothing unless N is 0, because no route has a mark.

- **`route get [to] ADDRESS [from ADDRESS] [iif IFACE] [oif IFACE | vrf VRF] [mark N] [tos TOS] [uid N] [ipproto PROTO] [sport N] [dport N] [flowlabel N] [fibmatch] [connected] [notify]`**\
  Ask the kernel for the way to ADDRESS. fibmatch shows the route it came from, and connected asks again from the source address found. flowlabel is the label of an IPv6 packet, and notify asks the kernel to tell of a change of the route. The length of a prefix is left out, with a warning. An ADDRESS of default is of the IP version of the other one, or else IPv4. With `-M`, as \[to] LABEL\[/LABEL]... says which labels the packet leaves with.

- **`route add|change|append|replace|del [TYPE] PREFIX [via ADDRESS] [dev IFACE] [src ADDRESS] [from PREFIX] [table TABLE | vrf VRF] [metric N] [proto PROTO] [scope SCOPE] [tos TOS] [realms REALMS] [pref low|medium|high] [expires SECONDS] [onlink] [METRIC]... [encap ENCAP] [ttl-propagate enabled|disabled] [nexthop HOP]... [nhid N]`**\
  PREFIX may be default. It is then of the IP version of the other addresses, or else IPv4, and addresses of both versions are an error, except after via FAMILY. Without a table, a route goes to main, and a local, broadcast, or anycast one to local. TYPE is unicast, local, broadcast, multicast, anycast, blackhole, unreachable, prohibit, or throw. METRIC is mtu, advmss, window, rtt, rttvar, reordering, cwnd, ssthresh, `rto_min`, initcwnd, initrwnd, quickack, `fastopen_no_cookie`, or hoplimit with a number, features ecn, or congctl NAME. lock before the number keeps the kernel from changing it. HOP is encap ENCAP, via \[FAMILY] ADDRESS, dev IFACE, weight N, onlink, and realms REALMS. nhid N sends the route to a next hop, or a group of them, that ip nexthop made.

  With `-M`, PREFIX is an MPLS label, and as \[to] LABEL\[/LABEL]... in the route or in a HOP puts these labels in its place. via link LLADDR names a neighbour by its hardware address. ttl-propagate says whether the time to live of the label goes on to the packet inside.

- **`route test [the words of add]`**\
  Ask for a route that is there already: the kernel answers that the file exists. It answers that there is no such file when it has no such route.

- **`route flush [the words of show]`**\
  Delete every route that show would list. It needs at least one word. With table cache it empties the IPv4 routing cache, and deletes no other route.

- **`route save [the words of show]`**\
  Write the routes that show would list to standard output, as address save does.

- **`route restore`**\
  Add the routes of such a file, from standard input. The routes without a gateway, of their own or of a next hop, go first, because a gateway must be within reach of one. A route with nhid needs the next hop of that number.

- **`route showdump`**\
  Show such a file.

## Encapsulation

encap ENCAP in a route or a next hop puts something around each packet that goes that way. Its words come first, and via, dev, and the rest follow.

- **`encap mpls LABEL[/LABEL]... [ttl N]`**\
  Put MPLS labels before the packet.

- **`encap ip | ip6 [id N] [dst ADDRESS] [src ADDRESS] [tos TOS] [ttl N] [hoplimit N] [tc N] [key] [csum] [seq] [geneve_opts CLASS:TYPE:DATA[,...] | vxlan_opts N | erspan_opts VERSION:INDEX:DIRECTION:HWID]`**\
  Say to an external tunnel device, such as a vxlan, where the packet goes. id is the number of the network. ip has ttl and tos, and ip6 hoplimit and tc.

- **`encap seg6 mode MODE segs ADDRESS[,ADDRESS]... [hmac KEY]`**\
  Send the packet by way of these IPv6 segments (RFC 8986). MODE is encap, inline, l2encap, encap.red, or l2encap.red. hmac is the number of a key.

- **`encap seg6local action ACTION [nh4 ADDRESS] [nh6 ADDRESS] [table TABLE] [vrftable TABLE] [iif IFACE] [oif IFACE] [srh segs ADDRESS[,ADDRESS]... [hmac KEY]] [flavors FLAVOR[,FLAVOR]...] [count]`**\
  Do what a segment of this host stands for. ACTION is End, End.X, End.T, End.DX2, End.DX4, End.DX6, End.DT4, End.DT6, End.DT46, End.B6, or End.B6.Encaps, and the kernel says which words each needs. FLAVOR is psp, usp, usd, or next-csid, which takes lblen N and nflen N. count counts the packets, which route show `-s` prints.

- **`encap ila LOCATOR [csum-mode MODE] [ident-type TYPE] [hook-type input|output]`**\
  Put another locator in the IPv6 address. csum-mode is adj-transport, neutral-map, no-action, or neutral-map-auto. ident-type is iid, luid, virt-v4, virt-uni-v6, virt-multi-v6, or nonlocal-addr.

- **`encap xfrm if_id N [link_dev IFACE]`**\
  Give the packet the number of an IPsec policy, for an external xfrm link.

## Next hops

A next hop is a way out that many routes can share. A route names it by its number, and follows when it changes.

- **`nexthop show [id N] [dev IFACE] [vrf VRF] [master DEVICE] [groups] [fdb] [protocol PROTO]`**\
  List the next hops that pass every one of these. protocol 0 (unspec) selects those that were added without a protocol. With `-s`, show whether a group counts packets.

- **`nexthop get id N`**\
  Show one next hop.

- **`nexthop add|replace [id N] {blackhole | [encap ENCAP] [via ADDRESS] [dev IFACE] [onlink] [fdb]} [protocol PROTO]`**\
  Add a next hop, or change the one with this number. fdb makes it one for the forwarding tables of bridges and VXLAN, not for routes.

- **`nexthop add|replace [id N] group N[,WEIGHT][/N[,WEIGHT]]... [fdb] [hw_stats on|off] [type mpath | type resilient [buckets N] [idle_timer SECONDS] [unbalanced_timer SECONDS]] [protocol PROTO]`**\
  Add a group of next hops, which share the traffic by weight. A resilient group keeps a table of buckets, so that few flows move when its members change.

- **`nexthop del id N`**\
  Delete a next hop. Its routes go with it, and it leaves its groups.

- **`nexthop flush [the words of show]`**\
  Delete the next hops that show would list, and say how many.

- **`nexthop bucket show [id N] [dev IFACE] [nhid N]`**\
  List the buckets of resilient groups. id is the group's, and nhid that of the next hop in the bucket.

- **`nexthop bucket get id N index N`**\
  Show one bucket.

## Neighbours

- **`neigh show [[to] PREFIX] [dev IFACE] [nud STATE] [master DEVICE | vrf VRF | nomaster] [proxy] [unused] [protocol PROTO]`**\
  STATE is permanent, noarp, reachable, stale, delay, probe, incomplete, failed, none, or all.

- **`neigh get [proxy] ADDRESS dev IFACE`**\
  Show one neighbour, or a proxy.

- **`neigh add|change|replace|del ADDRESS dev IFACE [lladdr LLADDR] [nud STATE] [proxy] [router] [use] [managed] [extern_learn] [protocol PROTO]`**\
  Change a neighbour.

- **`neigh flush [the words of show]`**\
  Delete the neighbours that show would list, other than the permanent and noarp ones unless nud names them.

## Rules

- **`rule show [SELECTOR]... [table TABLE]`**\
  List the rules that choose a routing table. A PREFIX without a word before it stands for to PREFIX. from all, to all, and 0 for a table, a mark, a tunnel, or an ipproto select every rule. TOS is hexadecimal, here and for routes. An action, such as goto, or realms is an error here and in flush. protocol PROTO selects by who added the rule, and only in flush.

- **`rule add|del [SELECTOR]... [priority N] [table TABLE | goto N | nop | nat ADDRESS | blackhole | unreachable | prohibit] [realms REALMS] [protocol PROTO] [suppress_prefixlength N] [suppress_ifgroup GROUP]`**\
  SELECTOR is not, from PREFIX, to PREFIX, iif IFACE, oif IFACE, fwmark N\[/MASK], tos TOS, dscp N\[/MASK], ipproto PROTO, sport and dport `N[-N]` or N\[/MASK], uidrange N-N, `tun_id` N, or l3mdev. The kernel takes a rule with nat, but does not change addresses any more, and ip warns of that.

- **`rule flush [SELECTOR]...`**\
  Delete the rules that rule show would list, except the one of priority 0.

- **`rule save|restore`**\
  Write the rules to standard output, or add those of a file from standard input. save takes no words. The kernel lets two equal rules stand, so restore doubles the rules that are still there.

- **`mrule [the words of rule]`**\
  The same for the rules that choose a table of multicast routes.

## Neighbour tables

- **`ntable show [dev IFACE] [name TABLE]`**\
  Show the settings of the tables that hold the neighbours: `arp_cache` for IPv4, `ndisc_cache` for IPv6, each as a whole and for each device. Times are in milliseconds. `-s` adds what each whole table counted.

- **`ntable change name TABLE [dev IFACE] SETTING NUMBER...`**\
  Change settings for one device, or those that new devices start with. SETTING is `base_reachable`, retrans, `gc_stale`, `delay_probe`, queue, `app_probes`, `ucast_probes`, `mcast_probes`, `anycast_delay`, `proxy_delay`, `proxy_queue`, or locktime. thresh1, thresh2, thresh3, and `gc_int` belong to the whole table, so they take no device, and the kernel changes them in its first network namespace alone.

## IPv6 tokens

- **`token [list | get] [dev IFACE]`**\
  List the token of each device: the lower half of the addresses that the kernel makes from the prefixes that routers advertise. :: stands for none. Devices without neighbours, such as lo, are left out.

- **`token set TOKEN dev IFACE`**\
  Set a token, such as ::53. The device must be up, and take the advertisements of routers.

- **`token del dev IFACE`**\
  Take the token away.

## TCP metrics

What the kernel remembers of the hosts that it had TCP connections to, and uses for the next one.

- **`tcp_metrics show [[address] PREFIX] [source ADDRESS]`**\
  List the hosts, with the age of each entry, the slow start threshold, congestion window, reordering, round-trip time, its variance, and, for TCP Fast Open, the segment size, the requests that were lost, and the cookie.

- **`tcp_metrics delete [address] ADDRESS [source ADDRESS]`**\
  Forget one host.

- **`tcp_metrics flush [[address] PREFIX] [source ADDRESS]`**\
  Forget the hosts that match, or all of them. `-s` counts them, and `-s` `-s` lists them.

## Statistics of links

- **`stats show [dev IFACE] [group GROUP [subgroup SUBGROUP [suite SUITE]]]...`**\
  Show what is counted for each link, or for one. Without a group, every group is shown. link has the counters of link show `-s`, and with `-s` or `-d` each kind of error. xstats has those of a bridge or a bond, and `xstats_slave` those of a port: subgroup bridge has the suites stp and mcast, and subgroup bond the suite 802.3ad. offload has `cpu_hit` for the packets that did not go through hardware, and `l3_stats` for what hardware routed, with `hw_stats_info` for whether that is on. afstats has mpls. A second subgroup or suite adds to the one before it.

- **`stats set dev IFACE l3_stats on|off`**\
  Ask the hardware to count what it routes, or not to.

## Monitor

- **`monitor [all | OBJECT]... [label] [all-nsid] [dev IFACE] [file FILE]`**\
  Print each change of the network as the kernel tells of it, until a signal ends ip. A row looks as it does in a list, after "Deleted" for something that is gone, or after "miss" for a neighbour that the kernel seeks. OBJECT is link, address, acaddress, maddress, route, mroute, rule, neigh, netconf, nexthop, nsid, prefix, or stats, whose name cannot be cut short. acaddress stands for anycast addresses, and prefix for the prefixes that routers advertise. Without an object, all of them are watched. `-4` and `-6` choose the changes of one IP version. Changes that come faster than ip can print are lost, and ip says so. A device that is renamed goes by its new name from then on.

- **`label`**\
  Print the kind of each row before it, in brackets. all does too.

- **`all-nsid`**\
  Watch every network namespace that this one has a number for as well, and print that number before each row, or current for this one. A row of another namespace names a device as this one names the device of the same index.

- **`dev IFACE`**\
  Leave out the links, addresses, routes, neighbours, and settings of the other devices. A route stays when one of its next hops leads to IFACE, and when it leads to no device, as a blackhole.

- **`file FILE`**\
  Show the messages of a file instead, such as rtmon(8) of the original writes. Every kind in it is shown.

## Multicast addresses

- **`maddress show [[dev] IFACE]`**\
  List the multicast addresses that devices listen to, with how many programs use one, if they are more than one. static marks an address that was set by hand.

- **`maddress add|del LLADDR dev IFACE`**\
  Set a link-layer address by hand, or take it away. IP groups are joined by programs, not here.

## Multicast routes

- **`mroute show [[to] PREFIX] [from PREFIX] [iif IFACE] [table TABLE]`**\
  List the routes that a multicast routing daemon set: source, group, input, and outputs. `-s` adds the packets and bytes. `-6` shows those of IPv6.

## Tunnel devices

- **`tuntap show`**\
  List the TUN and TAP devices, with their flags and owners. `-d` adds the processes that are attached to each. Further words are read and change nothing.

- **`tuntap add [[dev] NAME] mode tun|tap [user USER] [group GROUP] [pi] [one_queue] [vnet_hdr] [multi_queue]`**\
  Make a device that stays until tuntap del, for a program such as a VPN to attach to. A tun device carries IP packets, and a tap device Ethernet frames. user and group say who may attach without privilege. pi puts four bytes with the protocol before each packet, `vnet_hdr` adds the header that virtual machines use, and `multi_queue` lets several descriptors attach. Without a name the kernel chooses one.

- **`tuntap del [dev] NAME mode tun|tap [multi_queue]`**\
  Delete such a device. The mode and `multi_queue` must be the ones it was made with.

## VRF devices

A VRF is a link of its own, with a routing table. The links whose master it is use that table, and so do the sockets that are bound to it.

- **`vrf show [NAME]`**\
  List the VRF devices, each with its routing table.

- **`vrf identify [PID]`**\
  Print the VRF that a process was started in, or nothing. Without a PID, the process is ip itself.

- **`vrf pids NAME`**\
  Print the processes that were started in a VRF of this network namespace. Below a control group whose name ends in `-ns`, as those of a named namespace do, only the processes that this user can tell to be in this namespace count.

- **`vrf exec NAME COMMAND [ARGUMENT]...`**\
  Run a command in a VRF: each internet socket that it makes, or that a process it starts makes, is bound to the VRF's device. The command takes the place of ip, so the exit status is the command's. The name default stands for no VRF. This puts the command in the control group vrf/NAME of the version 2 hierarchy, below the group that ip is in, and mounts that hierarchy on `/run/cgroup2` when it is not mounted. In a network namespace other than the system's first, the group is SPACE-ns/vrf/NAME, where SPACE is the namespace's name, or net:\[N] with its number when it has none. It needs root.

netns exec leaves the VRF first, because the other namespace doesn't have the link.

## IPsec

A state, or security association, holds the keys that protect the packets of one direction, and a policy says which packets must be protected, and how. Programs such as an IKE daemon set both, and `ip xfrm` shows them, or sets them by hand. `-s` adds the limits, the counters, and the times.

- **`xfrm state show [nokeys] [ID] [mode MODE] [reqid N] [flag FLAG...]`**\
  List the states that match. ID is any of src ADDRESS, dst ADDRESS, proto PROTOCOL, and spi SPI, and PROTOCOL is esp, ah, comp, route2, or hao. An ADDRESS may be a prefix here. nokeys hides the keys, which are shown otherwise.

- **`xfrm state add|update ID [ALGORITHM]... [SETTING]...`**\
  Make a state, or change one. ID needs a proto. ALGORITHM is enc NAME KEY, auth NAME KEY, auth-trunc NAME KEY BITS, aead NAME KEY BITS, or comp NAME, with the kernel's names, such as cbc(aes). BITS is the length of what authenticates a packet. A KEY is hexadecimal digits after 0x, or else the text itself. Other users can read the arguments of a command, so give keys to `-batch`.

  The settings are mode transport, tunnel, beet, ro, or `in_trigger`; reqid N, which ties the state to a policy; seq N; mark MARK \[mask MASK]; `if_id` N; dir in or out; and coa ADDRESS, the care-of address of route2 and hao. sel SELECTOR says which packets it takes. replay-window N refuses packets that come again, and replay-seq, replay-oseq, replay-seq-hi, and replay-oseq-hi set where its counting starts. flag takes noecn, decap-dscp, nopmtudisc, wildrecv, icmp, af-unspec, align4, and esn, and extra-flag takes dont-encap-dscp and oseq-may-wrap. Either takes a number after 0x instead.

  limit WHAT N ends the state, or with soft asks for a new one: byte-soft, byte-hard, packet-soft, packet-hard, and in seconds from its start or its first use time-soft, time-hard, time-use-soft, and time-use-hard. encap espinudp, espinudp-nonike, or espintcp, with SPORT DPORT ADDRESS, carries the packets in UDP or TCP. output-mark MARK \[mask MASK] marks what goes out, tfcpad N pads each packet, ctx CONTEXT is a security context, and offload \[crypto | packet] dev IFACE dir in|out leaves the work to a network card.

- **`xfrm state allocspi ID [mode MODE] [mark MARK [mask MASK]] [reqid N] [seq N] [dir in|out] [min SPI max SPI]`**\
  Reserve a number for a state that is to come, and print it.

- **`xfrm state get|delete ID [mark MARK [mask MASK]]`**\
  Print or delete one state.

- **`xfrm state deleteall [ID] [mode MODE] [reqid N] [flag FLAG...]`**\
  Delete the states that show lists for the same words.

- **`xfrm state flush [proto PROTOCOL]`**\
  Delete all states, or those of one protocol.

- **`xfrm state count`**\
  Print how many states there are. `-s` adds the size of the kernel's table.

- **`xfrm policy show [nosock] [SELECTOR] [dir DIR] [index N] [ptype main|sub] [action allow|block] [priority N] [flag FLAG...]`**\
  List the policies that match. DIR is in, out, or fwd. SELECTOR is any of src PREFIX, dst PREFIX, dev IFACE, and proto PROTOCOL, and then sport PORT, dport PORT, type N and code N of ICMP, or key N of GRE. nosock leaves out the policies of single sockets.

- **`xfrm policy add|update SELECTOR dir DIR [SETTING]... [tmpl TEMPLATE]...`**\
  Make a policy, or change one. A packet that several policies match follows the one with the lowest priority N. The settings are also index N, ptype main or sub, action allow or block, flag localok or icmp, limit WHAT N, mark MARK \[mask MASK], `if_id` N, ctx CONTEXT, and offload packet dev IFACE.

  Each TEMPLATE names a state that the packet must go through: \[src ADDRESS] \[dst ADDRESS] proto PROTOCOL \[spi SPI] \[mode MODE] \[reqid N] \[level required|use]. With level use, the packet goes on without it when there is no such state. A policy without a template lets its packets pass as they are.

- **`xfrm policy get|delete SELECTOR|index N dir DIR [ptype main|sub] [mark MARK [mask MASK]] [if_id N] [ctx CONTEXT]`**\
  Print or delete one policy. Without an address in SELECTOR, it is one of IPv4, or with `-6` one of IPv6.

- **`xfrm policy deleteall`**, **`xfrm policy flush [ptype main|sub]`**\
  Delete the policies that show lists for the same words, or all of them. deleteall leaves the policies of single sockets, and those for more packets than the words say: one for 10.0.0.0/8 is not for src 10.0.0.0/24, and one for every type of ICMP is not for type 0.

- **`xfrm policy count`**\
  Print how many policies there are of each direction. `-s` adds those of sockets, and `-s` `-s` the size of the kernel's tables.

- **`xfrm policy set [hthresh4 LOCAL REMOTE] [hthresh6 LOCAL REMOTE]`**\
  Set how long both prefixes of a policy must be for the kernel to find it by a hash.

- **`xfrm policy setdefault [DIR accept|block]...`**, **`xfrm policy getdefault`**\
  Set, or print, what becomes of a packet that no policy matches.

- **`xfrm monitor [nokeys] [all-nsid] [all | EVENT]...`**\
  Print what the kernel says of states and policies, until a signal ends ip. EVENT is acquire, for a packet that needs a state; expire; SA, for states that come and go; policy; aevent, for counters; or report, for what a remote address may not send. `-t` adds the time of each.

## Settings of protocols

- **`netconf show [dev IFACE]`**\
  Show the forwarding settings of each device for IPv4, IPv6, and MPLS, with those for all devices and for new ones.

- **`addrlabel list`**\
  List the labels by which the kernel chooses an IPv6 source address (RFC 6724).

- **`addrlabel add|del prefix PREFIX label N [dev IFACE]`**\
  Label the addresses of a prefix, or take the label away.

- **`addrlabel flush`**\
  Delete every label.

## Network namespaces

A network namespace has links, addresses, routes, and sockets of its own. Its name is a file in `/run/netns` that is bound to it, and keeps it when no process is in it. A name has at most 255 bytes, with no slash.

- **`netns list`**\
  List the names in order, with the number by which this namespace knows each one that has a number.

- **`netns add NAME`**\
  Make a namespace, and name it. Its only link is lo, which is down, beside the ones that the kernel gives every namespace.

- **`netns attach NAME PID`**\
  Name the namespace that a process is in.

- **`netns set NAME {NUMBER | auto}`**\
  Give a namespace a number, or let the kernel choose one.

- **`netns delete NAME`**\
  Take the name away. The namespace ends with its last process, socket, and name.

- **`netns identify [PID]`**\
  Print the name of the namespace that a process is in, or else an empty line. Without a PID, the process is ip itself.

- **`netns pids NAME`**\
  Print the processes that are in a namespace.

- **`netns exec NAME COMMAND [ARGUMENT]...`**\
  Run a command in a namespace. It takes the place of ip, so the exit status is the command's. The command sees that namespace's devices in `/sys`. Each file of `/etc/netns/NAME` is bound over the file of that name in `/etc`, which must exist. Only the command sees these mounts. In a batch, ip goes on when the command ends.

- **`ip -all netns exec COMMAND [ARGUMENT]...`**\
  Run a command in each namespace that has a name, one after another, with a heading before each. The exit status is 0, unless a signal ends a command. That also ends the run, with status 1.

- **`netns monitor`**\
  Print each name as it is added or deleted, until a signal ends ip.

- **`netns list-id [target-nsid NUMBER] [nsid NUMBER]`**\
  List the numbers of namespaces, or one of them. With target-nsid, list the numbers that the namespace of that number gives, each with the one it has here.

## Exit status

0 on success, 1 for a wrong value or a failed command, 2 when the kernel refuses, and 255 for a word or a namespace that ip doesn't know.

## Files

The names of tables, protocols, scopes, groups, and realms come from `/etc/iproute2` or `/usr/share/iproute2`. `/run/netns` holds the names of namespaces, and `/etc/netns/NAME` the files that stand in for those in `/etc`.

## Limits

A batch that runs with `-n` in a namespace that has files in `/etc/netns` cannot add or attach a name, because no other process would see it.

These parts of ip are left out: the other objects, which are fou, ila, ioam, l2tp, macsec, mptcp, sr, and tunnel; a program for xdp, xdpgeneric, xdpdrv, or xdpoffload; and, for a new route or next hop, encap bpf, ioam6, and rpl, and endpoint of encap seg6local, though one that is there is shown. Each is refused with an error.

Of the tunnels, ip makes geneve and vxlan alone: amt, bareudp, erspan, gre, gretap, gtp, ip6erspan, ip6gre, ip6gretap, ip6tnl, ipip, sit, vti, and vti6 are refused before the kernel is asked. can, dsa, ipoib, macsec, netdevsim, pfcp, rmnet, team, `virt_wifi`, and wwan links take no arguments here, and one is refused by name. `-d` shows the settings of a link of the kinds erspan, gre, gretap, ip6erspan, ip6gre, ip6gretap, ip6tnl, ipip, sit, vti, and vti6 that is there, and only the name of the others.

## Differences

Where the original program does something else, ip is stricter or says more:

- More than 16 addresses for a bond are an error. The original leaves out the rest and says nothing.
- `-echo` with `-j` prints a list of objects for a route, a rule, and a next hop. The JSON of the original has two braces for one there, and cannot be parsed.
- A batch with `-echo` prints a link when a line makes it, and again when a later line deletes it. The original leaves out the second.
- A setting after the name in link delete is an error, and the original ignores it.
- `protodown_reason` 31 is listed like the others. The original leaves it out.
- Every vf N of a link set counts. The original sends each in a list of its own, and the kernel heeds only the last. A vf is an error in link add, where the original ignores it, and a mac of the wrong length is refused.
- route get with connected asks the second time from the address that the first answer prefers, as the original's manual page says. The original asks the same question twice.
- With `-j`, links that a filter leaves out are not in the list. The original has an empty object, {}, for some of them.
- address save heeds every word of show. The original heeds only the device, and saves the rest too.
- A filter after address, route, or rule restore is an error. The original ignores it, and adds all of the file.
- address, route, and rule restore go on after something that the kernel refuses, and route restore adds a route by several next hops, or by nhid, after the routes that it needs. The original stops at one, and leaves the rest of the routes out.
- vrf exec in a namespace without a name has a control group of its own. The original uses the group of the first namespace, and so moves the sockets of that namespace's VRF of the same name to another device.
- nexthop show and nexthop flush heed every word. The original heeds nothing beside id, and takes protocol 0 for any protocol, so its flush deletes more.
- monitor follows a device's new name. The original goes on with the one that the device had when ip started.
- route restore reads a pipe. The original needs a file that it can read twice.
- Each row of monitor and address showdump ends its line with `-br` too. The original prints short rows after one another on one line.
- The JSON of tuntap show `-d` names each process in an object of its own. That of the original cannot be parsed. route showdump and netconf show for one family print JSON when it is asked for, and the original prints text.
- A next hop's weight of more than 256 is shown. The original shows such a weight without its high part.
- maddress add needs an address. The original adds one of zeros without it, and in a batch it repeats its first change in place of the later ones.
- netconf show, token list, and a second prefix after `tcp_metrics` show refuse a word that they don't know or cannot use, and the original ignores it.
- ntable change refuses a number that needs more than 32 bits where the kernel keeps no more. The original keeps the low part.
- `tcp_metrics` takes source beside an address, which the original calls a duplicate. It prints how long ago a Fast Open request was lost in seconds. The original divides the time by a thousand too often.
- encap seg6 needs mode and segs, and hmac a number. The original sends the kernel an empty segment, or no key, in their place. encap mpls may be the last word of a route.
- `-M` with an object that has no part in MPLS is an error. The original shows nothing, or passes on an error of the kernel. mrule takes a PREFIX, which the original cannot read.
- monitor all dev IFACE leaves out the statistics of other devices too, and stats show ends its lines with `-o`. The original does neither.
- xfrm refuses a device that does not exist in a selector, and a protocol above 255. The original puts every device, or tcp, in their place, so that a policy takes in more or other packets than it says.
- xfrm policy deleteall deletes policies of ptype sub, and those with a mark or an `if_id`, too. The original does not find them, and stops there with an error. It leaves policies for more packets than the selector says, such as those with a shorter prefix, or for every type where the selector has type 0. The original deletes them.
- `-6` xfrm policy get and delete, with a selector without addresses, take the policy of IPv6. The original takes the one of IPv4.
- xfrm monitor nokeys hides the keys. The original shows them. An error about a key of xfrm state, or about a word where a key may stand by mistake, does not show the word, because the errors of a script can end up in a log. The original shows it.
- A batch goes on after xfrm state or policy, show or deleteall, and with `-force` after an error of the kernel for xfrm. The original ends the batch there, and after show or deleteall its status is 0.
- `-s` with xfrm state shows seq as one hexadecimal number. The original prints decimal digits after 0x, with the bytes in the other order.

## Where it works

ip uses rtnetlink(7) on Linux and Breenix. Breenix's kernel lists links, and sets one up or down, its MTU, and its name while it is down. For IPv4 and IPv6 it lists, adds, changes, and deletes addresses, routes of the main table, and neighbors, and says which way a packet takes (route get). A route there is unicast or unreachable and has a gateway, onlink too, a device, and a metric. One of IPv6 may have an end, as an IPv6 address may. monitor shows changes of links, addresses, routes, and neighbors, and those of other objects never come.

Breenix's kernel refuses the rest with a message, mostly with status 2: links that are made or deleted and their other settings, routes with src or in another table, a peer address, an IPv4 address with a lifetime, IPv6 addresses on lo, proxies, network namespaces, rule, nexthop, netconf, ntable, mroute, addrlabel, stats, `tcp_metrics`, and xfrm.

An older Breenix refuses monitor too. The kernel of a still older one has no netlink, so there ip reads proc(5) tables and interface requests. It shows addresses, links, routes, and IPv4 neighbors, sets a link up or down or its MTU, adds and deletes IPv4 routes with via, dev, and metric, and deletes IPv4 neighbors. Any other change, route get, and save fail with "RTNETLINK answers: Operation not supported" and status 2. Those tables don't hold IPv6 neighbors, or how long an address lasts, and ip leaves those out.

macOS has neither, so a live read or change there fails with "network configuration is not supported on this host".

## Related

[ifconfig(8)](ifconfig.md), [route(8)](route.md), [arp(8)](arp.md), [ss(8)](ss.md), [ipmaddr(8)](ipmaddr.md), [nsenter(1)](nsenter.md), [unshare(1)](unshare.md), netdevice(7), rtnetlink(7)

[Manual page](../../userland/man/pages/man8/ip.8) · [All commands](README.md)
