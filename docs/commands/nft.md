<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/nft.8. Do not edit it by hand. -->

# nft

Set, show, and change the rules of the firewall.

Compared with **nftables 1.1.3**, the version in Debian 13, in 490 of its [522 test cases](../../userland/nft/suite).

**Where it works:** Linux: yes · macOS: only checks files (`-c`) · FreeBSD: only checks files (`-c`) · Breenix: yes, without objects and some statements

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Commands](#commands) · [Matches](#matches) · [Statements](#statements) · [Joining rules](#joining-rules) · [Files](#files) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

```
flush ruleset
table inet filter {
    chain input {
        type filter hook input priority filter; policy drop;
        ct state established,related accept
        ct state invalid drop
        iif lo accept
        meta l4proto { icmp, ipv6-icmp } accept
        tcp dport { 22, 80, 443 } accept
    }
}
```

The rules of a server, as a file. Only answers, ping, and connections to three ports come in.

```sh
nft -c -f /etc/nftables.conf && nft -f /etc/nftables.conf
```

Check a file, and set its rules.

```sh
nft -a list chain inet filter input
nft delete rule inet filter input handle 7
```

Find a rule's handle, and delete the rule.

```sh
nft add set inet filter blocked '{ type ipv4_addr; flags timeout; }'
nft insert rule inet filter input ip saddr @blocked drop
nft add element inet filter blocked '{ 192.0.2.7 timeout 1h }'
```

Block addresses for a time, without another change to the rules.

```sh
nft list ruleset > rules.nft
```

Save all rules.

## Usage

```
nft [OPTION]... COMMAND
nft [OPTION]... -f FILE
nft [OPTION]... -i
```

Tell the kernel which packets pass, which ones it drops, and which ones it changes on the way.

A table holds chains, sets, maps, and objects such as counters. A chain holds rules, which are tried one after the other. A chain with a type and a hook sees the packets there, and any other chain runs when a rule jumps to it. A rule is a list of matches, such as "tcp dport 22", and of statements, such as "accept". It ends at the first match that does not fit the packet.

The commands of one run are one transaction: the kernel makes all of the changes at once, or none of them after a mistake anywhere, also in a command that only shows something. A firewall is never half set up. With one command on the command line, quote what the shell would read itself, such as braces, semicolons, and asterisks.

What "nft list ruleset" prints is a file that `-f` reads. It adds to what is there, so begin such a file with "flush ruleset" to replace all of it.

The kernel forgets the rules at a restart. Keep them in a file, usually `/etc/nftables.conf`, and read it at startup. Changing and showing rules needs root.

## Options

- **`-f`**, **`--file FILE`**\
  Do the commands in FILE, or in standard input for `-`

- **`-D`**, **`--define NAME=VALUE`**\
  Give the variable `$NAME` a value, with `-f`

- **`-i`**, **`--interactive`**\
  Read commands from the terminal, with a history. Each line is a transaction. "quit" ends it

- **`-I`**, **`--includepath DIR`**\
  Look for included files in DIR too. Without it, they are looked for in `/etc`

- **`-c`**, **`--check`**\
  Check the commands, also with the kernel, and change nothing. "reset" only shows the counts then

- **`-o`**, **`--optimize`**\
  Join rules of a table's block that ask for the same things, and say which. See [Joining rules](#joining-rules). With `-c`, it only shows them

- **`-a`**, **`--handle`**\
  Show the handle of each thing, the number by which delete, replace, and insert find a rule

- **`-s`**, **`--stateless`**\
  Leave out counts, and everything else that changes by itself

- **`-t`**, **`--terse`**\
  Leave out the elements of sets and maps

- **`-S`**, **`--service`**\
  Show ports by the names of their services

- **`-N`**, **`--reversedns`**\
  Show addresses by the names of their hosts, which asks the name server

- **`-u`**, **`--guid`**\
  Show users and groups by name

- **`-n`**, **`--numeric`**\
  Show numbers in place of every name, and lengths of time in seconds

- **`-y`**, **`--numeric-priority`**\
  Show the priorities of chains as numbers

- **`-p`**, **`--numeric-protocol`**\
  Show protocols as numbers

- **`-T`**, **`--numeric-time`**\
  Show lengths of time in seconds

- **`-j`**, **`--json`**\
  Print JSON, and read it with `-f`

- **`-e`**, **`--echo`**\
  Print what was added, with `-a` also its handles

- **`-d`**, **`--debug LEVEL`**\
  Print what goes to the kernel step by step. The only level is netlink

- **`-h`**, **`--help`**\
  Show this guide

- **`-v`**, **`--version`**\
  Show the version

- **`-V`**\
  Show the version, and what this program was built with

## Commands

FAMILY is ip (the default), ip6, inet (ip and ip6 together), arp, bridge, or netdev.

- **add table \[FAMILY] TABLE \[{ ... }]**\
  Make a table, with what the braces hold. "create" in place of add is an error when it is there

- **add chain \[FAMILY] TABLE CHAIN \[{ type TYPE hook HOOK \[device DEVICE] priority N; \[policy accept|drop;] }]**\
  Make a chain. TYPE is filter, nat, or route. HOOK is prerouting, input, forward, output, postrouting, ingress, or egress. The lowest priority goes first: a number, or a name such as raw, mangle, dstnat, filter, security, or srcnat, also with a number added, as in "filter + 10"

- **rename chain \[FAMILY] TABLE CHAIN NAME**\
  Give a chain another name

- **add rule \[FAMILY] TABLE CHAIN \[handle N|index N] STATEMENT...**\
  Put a rule at the end of a chain, or behind the one that is named. "insert" puts it first, or in front of that one

- **replace rule \[FAMILY] TABLE CHAIN handle N STATEMENT...**\
  Put another rule in a rule's place

- **add set \[FAMILY] TABLE SET { type TYPE; \[flags FLAG,...;] \[timeout TIME;] \[elements = { ... };] }**\
  Make a set. FLAG is constant, interval, timeout, or dynamic. "typeof EXPRESSION" also gives the type, size limits how many elements there are, and auto-merge joins ranges that touch

- **add map \[FAMILY] TABLE MAP { type TYPE : TYPE; \[elements = { KEY : VALUE, ... };] }**\
  Make a map. "verdict" as the second type gives a decision for each key

- **add element \[FAMILY] TABLE SET { ELEMENT \[timeout TIME] \[comment TEXT], ... }**\
  Add elements. "get" shows some of them, and "delete" takes them away

- **add counter|quota|limit|ct helper|ct timeout|ct expectation|synproxy|secmark \[FAMILY] TABLE NAME \[{ ... }]**\
  Make an object that rules share by its name

- **add flowtable \[FAMILY] TABLE NAME { hook ingress priority N; devices = { DEVICE, ... }; }**\
  Make a table of connections whose packets take the short way

- **delete table|chain|rule|set|map|element|counter|... \[FAMILY] TABLE \[NAME] \[handle N]**\
  Take something away. "destroy" is no error when it is not there

- **flush ruleset|table|chain|set|map \[FAMILY] \[TABLE] \[NAME]**\
  Take away every table, the rules of a table or of a chain, or the elements of a set

- **list ruleset|tables|chains|sets|maps|counters|... \[FAMILY]**\
  Show everything, or all things of a kind

- **list table|chain|set|map|counter|... \[FAMILY] TABLE \[NAME]**\
  Show one of them

- **list hooks \[FAMILY] \[device DEVICE]**\
  Show what the kernel runs at each hook, in order

- **reset counters|quotas|rules|counter|quota|rule|set|map|element ...**\
  Show counts, and set them to zero. Beside a reset only other resets and lists can stand, and nothing is set to zero after a mistake in any of them

- **describe EXPRESSION|TYPE**\
  Show the type of an expression and the names of its values

- **monitor \[new|destroy] \[tables|chains|rules|sets|elements|ruleset|trace]**\
  Show changes as they happen, or the way of the packets for which a rule says "meta nftrace set 1"

## Matches

- **`Headers`**\
  ether, vlan, arp, ip, ip6, icmp, icmpv6, igmp, tcp, udp, udplite, dccp, sctp, th, ah, esp, comp, gre, geneve, and vxlan, with the name of a field: "ip saddr 192.0.2.0/24", "tcp flags syn"

- **`Options`**\
  tcp option, ip option, exthdr, hbh, rt, frag, dst, mh, sctp chunk, and dccp option

- **`meta`**\
  About the packet: iif and oif (interfaces by number), iifname and oifname (by name), mark, protocol, nfproto, l4proto, length, priority, skuid, skgid, pkttype, cpu, cgroup, iifgroup, time, day, hour, and others

- **`ct`**\
  About its connection: state, status, mark, direction, expiration, helper, label, zone, bytes, packets, avgpkt, id, count, and "original" or "reply" with an address or a port

- **`Others`**\
  fib (what the routing table says), rt, socket, osf, ipsec, numgen, jhash, symhash, and `"@th,16,16"` for bits at a place

- **`Checks`**\
  A field is read only in a packet that has its header: "tcp dport 22" checks first that the packet is TCP. This check is left out only behind a match that lets nothing else through: a field that has one value, such as "meta l4proto tcp", or a list in braces in which every value fits. A set with a name, a range, "!=", and a field with & or a shift say nothing here. Once "ether type", "ip protocol", or another field that says what comes next is written, what was said about the headers from there on no longer counts

- **`Values`**\
  A value, a range (1024-65535), a prefix (192.0.2.0/24), or a set in braces, "!=" in front for all others, and \<, >, \<=, and >=. A dot joins fields: "ip saddr . tcp dport { 192.0.2.1 . 22 }". `@NAME` is a set with a name. For flags, "tcp flags syn / syn,ack" looks only at those after the slash

- **`Bits`**\
  &, |, ^, \<\<, and >> work on a field before it is compared: "tcp dport & 0xff00 == 0x1f00". A value that no shift to the left can give, such as "meta mark \<\< 1 == 3", is a mistake. A shifted value can have more bits than its field, so a set with a name whose type is too narrow for it is refused

## Statements

- **`Decisions`**\
  accept, drop, queue, continue, return, jump CHAIN, goto CHAIN, reject \[with icmp|icmpv6|icmpx TYPE|tcp reset], and vmap with a map of them

- **`Addresses`**\
  snat to, dnat to, masquerade, redirect, tproxy, and notrack

- **Counts and limits**\
  counter, quota, last, "limit rate \[over] N/second \[burst N packets]", and "ct count \[over] N"

- **`Changes`**\
  Any field, meta, or ct that can be written, followed by "set VALUE"

- **`Sets`**\
  `"add @SET { KEY [timeout TIME] [STATEMENT] }"`, update, and delete

- **`Others`**\
  log \[prefix TEXT] \[level LEVEL] \[group N], dup, fwd, flow add, synproxy, ct helper set, meter, comment, and xt, which is only shown

## Joining rules

With `-o`, rules that follow each other in a chain of a "table" block become one rule, which the kernel tries in one step:

```sh
ip saddr 192.0.2.1 accept                 ip saddr { 192.0.2.1, 192.0.2.2 } accept
ip saddr 192.0.2.2 accept
```

```
tcp dport 22 accept                       tcp dport vmap { 22 : accept, 23 : drop }
tcp dport 23 drop
```

```
iifname eth0 ip saddr 192.0.2.1 accept    iifname . ip saddr { eth0 . 192.0.2.1, eth1 . 192.0.2.2 } accept
iifname eth1 ip saddr 192.0.2.2 accept
```

```
tcp dport 80 dnat to 10.0.0.1:8080        dnat to tcp dport map { 80 : 10.0.0.1 . 8080, 81 : 10.0.0.2 . 8081 }
tcp dport 81 dnat to 10.0.0.2:8081
```

Values can be ranges, networks, and lists. The lines of the rules go to standard error, and each new rule goes to standard output.

Rules are joined only where the new rule does the same as they did. So they compare with a value, and not with !=, \<, or `@SET`, and they compare before they do anything else. What they do then is count, log, notrack, reject, translate, or give a verdict. With different verdicts, each element of the map can have a counter, but a log would be written for all of them, so such rules stay. A packet that fits two rules ends a group, unless both accept it or both drop it. Rules with a limit, a quota, or "set" stay too. Counts add up in one counter, and comments are lost.

Nothing is joined over a rule that jumps or goes to another chain, or that lets the packet go on with notrack, because what later rules ask for may have changed then. Such a rule can only be the last one of a group.

## Files

A file has a command on each line, or with a semicolon after it, and comments after #. A backslash continues a line. A block such as "table inet filter { ... }" adds everything in it. "define NAME = VALUE" makes `$NAME`, redefine and undefine change it, and 'include "FILE"' reads another file, or all that fit a pattern such as `"/etc/nftables.d/*.nft"`. Files can include each other 16 deep.

A name that is a word of the language, or has other signs than letters, digits, and `_` in it, stands in quotes: 'table ip "drop"'. Text in single quotes may have double quotes in it, and `$NAME` is not replaced there. Lists are written the same way, so they can be read again. A name that cannot be written so stands as its number.

Every rule of a list is read back before it is shown, and must make the steps that the kernel has. Where a short form does not, the list has each match written out, so it can be longer than what was typed: "ip protocol tcp tcp dport 22". A rule that no form gives again has the remark "this rule cannot be written back" in square brackets. `"-f"` refuses it, and the exit status is 1.

With `-j`, "add" puts a rule at the end of its chain, also when the rule has a handle. "insert" and "index" give it another place. An element's time left is "expires", in whole seconds, and where that is not all of it, `"expires_ms"` has it in milliseconds.

## Exit status

0, or 1 after an error or a list with a rule that cannot be written back. An error shows its line and column, and the marks below the line stand under the words that it is about.

## Limits

Nothing that the kernel holds is left out of a list. A step that this program does not know is shown by its name in square brackets, and a file that holds one is refused.

Rules of the iptables command belong to it. An extension in them, such as `"-m recent"`, is shown as "xt" with its name, because only iptables knows what its bytes mean. Change such rules with iptables, and keep them with iptables-save.

"monitor" writes changes as text or, with "json" or `-j`, as JSON. It refuses "xml".

Which matches and statements work depends on the kernel, and what it refuses is told with its reason. Breenix filters and translates addresses in the families ip, ip6, and inet, in every hook but ingress and egress. It refuses the other families, chains of type route, objects with a name, sets that rules fill, sets with counters, maps to anything but a verdict, intervals in joined fields, and translations of whole networks. Of matches, it refuses shifts, fib, socket, osf, numgen, jhash, quota, rt, all of ct but the state, the status, and the direction, IPv6 extension headers, IPv4 and TCP options, Ethernet headers, and of meta the mark, the owner, the cgroup, the priority, the time, and random. Of statements, it refuses queue, notrack, last, log group, dup, tproxy, synproxy, and changes to a packet or its marks.

A field that is set from a field of another kind gets its number: "ip id set meta mark" is no mistake, though the two are different things. A number that is longer than the field is a mistake. The kernel refuses a shift of a field of three bytes, such as "ip6 flowlabel \<\< 4".

If other programs change the rules without a pause while they are read, a list ends with an error after 100 attempts.

Values can stand 100 deep in brackets, and 100 signs such as | can follow each other.

## Related

[ip(8)](ip.md), [ss(8)](ss.md), conntrack(8), [sysctl(8)](sysctl.md), services(5)

[Manual page](../../userland/man/pages/man8/nft.8) · [All commands](README.md)
