<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ethtool.8. Do not edit it by hand. -->

# ethtool

Show how a network port runs, or set it.

Compared with **ethtool 6.14.2**, the version in Debian 13, in 142 of its [159 test cases](../../userland/ethtool/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** `-d` names the registers of the drivers e1000, e1000e, igb, and tg3, and shows those of all others in hexadecimal.

## Examples

See whether a port has a link, and how fast it is.

```sh
ethtool eth0
```

Let a port offer only 100 Mb/s, and go back to all that it can do.

```sh
ethtool -s eth0 speed 100 duplex full
ethtool -s eth0 autoneg on
```

Find the counters of errors that are not 0.

```sh
ethtool -S eth0 | grep -i err | grep -v ': 0$'
```

Wake the computer with a magic packet.

```sh
ethtool -s eth0 wol g
```

Give packets for one port of TCP a queue of their own.

```sh
ethtool -N eth0 flow-type tcp4 dst-port 443 action 2
```

Take the light that a module receives, for a script.

```sh
ethtool --json -m eth0 | jq '.[0]'
```

## Usage

```
ethtool [FLAG]... PORT
ethtool [FLAG]... OPTION PORT [PARAMETER [VALUE]]...
ethtool [--json] --monitor [OPTION] [PORT]
```

Without an option, show the link of a network port: the speeds that it and the other end have, the speed and duplex that it runs at, how it wakes the computer, and whether the link is up. An option shows or sets something else. What a port has depends on its device and on the driver, and the kernel says so when there is no such thing.

Setting something takes effect at once, and lasts until the computer restarts. A wrong speed can cut the connection that you are working over. Anyone may look at most things. Setting them needs the rights of root, or `CAP_NET_ADMIN` on Linux, and so does reading registers and memory.

ethtool asks the kernel through generic netlink, and through the older SIOCETHTOOL calls for what is only there, or when the kernel has no such netlink family.

For the options that show something through netlink, `*` stands for every port that has it.

## Options

### Flags, before the option

- **`-j`**, **`--json`**\
  Print JSON. An option that has none refuses it.

- **`-I`**, **`--include-statistics`**\
  Add the counters that belong to what is shown, for `-a`, `--show-fec`, `--show-mm`, and `-T`.

- **`--phy N`**\
  Ask the PHY with this number, of those that `--show-phys` lists.

- **`--disable-netlink`**\
  Use the older calls alone.

- **`--debug N`**\
  Show the messages to and from the kernel, on standard error. N is a sum: 2 for a line for each message, 4 for the bytes of what is sent, and 8 for those of what is received.

### The link

- **`-s`**, **`--change PORT PARAMETER VALUE...`**\
  Set the link. The parameters are:

  - **`speed MBPS`**, **`duplex half|full`**, **`lanes N`**\
    With autonegotiation, the port then offers the modes with this speed, this duplex, and this many lanes. Without it, it runs that way.

  - **`autoneg on|off`**\
    Negotiate with the other end. On alone offers all that the port can do.

  - **`advertise BITS[/MASK]`**, **`advertise MODE on|off ... [--]`**\
    Offer these modes, as a number in hexadecimal or by the names that the port shows, such as 1000baseT/Full.

  - **`port tp|aui|bnc|mii|fibre|da`**, **`mdix auto|on|off`**\
    The connector, and whether the pairs are crossed.

  - **`master-slave preferred-master|preferred-slave|forced-master|forced-slave`**\
    Which end gives the clock.

  - **`phyad N`**, **`xcvr internal|external`**\
    The address of the PHY, and which transceiver.

  - **`wol LETTERS|BITS`**\
    What wakes the computer: `p` for activity of the PHY, `u`, `m`, and `b` for unicast, multicast, and broadcast, `a` for ARP, `g` for the magic packet, `s` for a magic packet with the password, `f` for the filters, and `d` for nothing.

  - **`sopass XX:XX:XX:XX:XX:XX`**\
    The password of the magic packet.

  - **`msglvl N|TYPE on|off ... [--]`**\
    What the driver writes into the kernel's log.

- **`-r`**, **`--negotiate PORT`**\
  Negotiate with the other end again.

- **`-a`**, **`--show-pause PORT [--src aggregate|emac|pmac]`**\
  Show whether the port sends and heeds pause frames.

- **`-A`**, **`--pause PORT [autoneg|rx|tx on|off]...`**\
  Set it.

- **`--show-eee PORT`**, **`--set-eee PORT [eee on|off] [tx-lpi on|off] [tx-timer USECS] [advertise MODES]`**\
  Energy-Efficient Ethernet, with which an idle link rests.

- **`--show-fec PORT`**, **`--set-fec PORT encoding auto|off|rs|baser|llrs...`**\
  Forward error correction.

- **`--show-phys PORT`**\
  List the PHYs of the port.

- **`--cable-test PORT`**\
  Test each pair of the cable, and print what is wrong with it and where. The link goes down meanwhile.

- **`--cable-test-tdr PORT [first METERS] [last METERS] [step METERS] [pair N]`**\
  Print how much of a pulse comes back from each distance.

### The driver and its device

- **`-i`**, **`--driver PORT`**\
  Show the driver, its version, the firmware, and the place on the bus.

- **`-P`**, **`--show-permaddr PORT`**\
  Show the address that the port was made with.

- **`-d`**, **`--register-dump PORT [raw on|off] [hex on|off] [file NAME]`**\
  Show the device's registers. Those of the drivers e1000, e1000e, igb, and tg3 have names; `hex on` leaves them out. `raw on` writes the bytes, and `file` shows what such bytes in a file say, with the names of the port's driver.

- **`-e`**, **`--eeprom-dump PORT [raw on|off] [offset N] [length N]`**\
  Show the device's memory.

- **`-E`**, **`--change-eeprom PORT [magic N] [offset N] [length N] [value N]`**\
  Write a byte of it, or without `value` the bytes of standard input. The driver wants its own magic number, and a wrong byte can make the device useless.

- **`-f`**, **`--flash PORT FILE [REGION]`**\
  Have the driver put firmware on the device, from a file in `/lib/firmware`.

- **`-p`**, **`--identify PORT [SECONDS]`**\
  Blink a light on the port, so that you find it. Without a number, until it is interrupted.

- **`-t`**, **`--test PORT [offline|online|external_lb]`**\
  Let the device test itself. An offline test, which is the usual one, stops the traffic.

- **`-w`**, **`--get-dump PORT [data FILE]`**, **`-W`**, **`--set-dump PORT N`**\
  Show the size of the firmware's dump, or write it into a file, and choose what is in it.

- **`--reset PORT flags N|all|PART...`**\
  Reset parts of the device: `mgmt`, `irq`, `dma`, `filter`, `offload`, `mac`, `phy`, `ram`, and `ap`, or `dedicated` for all of these. With `-shared` at its end, the name means what the port shares with others.

- **`--get-tunable PORT NAME...`**, **`--set-tunable PORT NAME N...`**\
  Of the driver: `rx-copybreak`, `tx-copybreak`, `tx-buf-size`, and `pfc-prevention-tout`.

- **`--get-phy-tunable PORT NAME`**, **`--set-phy-tunable PORT NAME on|off`**\
  Of the PHY: `downshift` (with `count` *N*), `fast-link-down` (with `msecs` *N*), and `energy-detect-power-down` (with `msecs` *N*).

- **`--show-priv-flags PORT`**, **`--set-priv-flags PORT FLAG on|off...`**\
  Switches that only this driver has.

### Packets

- **`-S`**, **`--statistics PORT [--all-groups|--groups GROUP...] [--src SOURCE]`**\
  Show the driver's counters, or those that every driver counts in the same way, in the groups `eth-phy`, `eth-mac`, `eth-ctrl`, `rmon`, and `phydev`.

- **`--phy-statistics PORT`**\
  Show the counters of the PHY.

- **`-k`**, **`--show-features PORT`**, **`-K`**, **`--features PORT FEATURE on|off...`**\
  Show or set the work that the device does for the kernel. A feature has the name that `-k` shows, or a short one: `rx`, `tx`, `sg`, `tso`, `gso`, `gro`, `lro`, `rxvlan`, `txvlan`, `ntuple`, and `rxhash`. When something else changed too, or stayed as it was, `-K` says so.

- **`-g`**, **`--show-ring PORT`**, **`-G`**, **`--set-ring PORT PARAMETER VALUE...`**\
  How many packets can wait: `rx`, `rx-mini`, `rx-jumbo`, `tx`, `rx-buf-len`, `cqe-size`, `tx-push-buf-len`, `tcp-data-split` (`auto`, `on`, or `off`), `tx-push`, and `rx-push`.

- **`-l`**, **`--show-channels PORT`**, **`-L`**, **`--set-channels PORT [rx|tx|other|combined N]...`**\
  How many queues share the work.

- **`-c`**, **`--show-coalesce PORT`**, **`-C`**, **`--coalesce PORT PARAMETER VALUE...`**\
  How long, or for how many packets, the device waits before it interrupts: `rx-usecs`, `rx-frames`, `tx-usecs`, `tx-frames`, and each of them with `-irq`, `-low`, or `-high` at its end; `adaptive-rx` and `adaptive-tx` (`on` or `off`); `pkt-rate-low`, `pkt-rate-high`, `sample-interval`, `stats-block-usecs`, `cqe-mode-rx`, `cqe-mode-tx`, `tx-aggr-max-bytes`, `tx-aggr-max-frames`, and `tx-aggr-time-usecs`.

- **`-Q`**, **`--per-queue PORT [queue_mask BITS] -c|-C PARAMETER VALUE...`**\
  The same for some queues alone.

- **`-x`**, **`--show-rxfh PORT [context N]`**\
  Show how the hash of a received packet chooses its queue.

- **`-X`**, **`--rxfh PORT PARAMETER...`**\
  Set it: `hkey` `XX:XX:...`, `hfunc` *NAME*, `xfrm symmetric-xor`|`none`, and one of `equal` `N,` `weight` `W0 W1 ...`, and `default`. `start` *N* is the first queue of `equal` and `weight`. `context new` makes another table, and `context` *N* `delete` removes it.

- **`-n`**, **`--show-ntuple PORT [rule N|rx-flow-hash TYPE [context N]]`**\
  Show the rules that choose a queue for packets, or the fields of a type of packet that are hashed.

- **`-N`**, **`--config-ntuple PORT rx-flow-hash TYPE FIELDS [context N]`**\
  Set these fields, by letters: `m` the link's destination, `v` the VLAN, `t` the protocol, `s` and `d` the addresses, `f` and `n` the first two bytes after the IP header and the next two, which are the ports, `e` the tunnel's number, and `r` for dropping the packets.

- **`-N`**, **`--config-ntuple PORT delete N`**\
  Remove a rule.

- **`-N`**, **`--config-ntuple PORT flow-type TYPE [FIELD VALUE [m MASK]]... [action N] [loc N]`**\
  Add a rule. The types are `ether`, `ip4`, `tcp4`, `udp4`, `sctp4`, `ah4`, `esp4`, and the same with a 6. The fields are `src`, `dst`, and `proto` for ether; `src-ip`, `dst-ip`, `tos` or `tclass`, `l4proto`, `src-port`, `dst-port`, `spi`, and `l4data` for the others; and `vlan-etype`, `vlan`, `user-def`, and `dst-mac` for all. A bit that is set in the mask is not compared. The action is the number of a queue, `-1` to drop the packet, or `-2` to wake the computer. `vf` and `queue` name a queue of a virtual function, and `context` a table of `-X`.

- **`-T`**, **`--show-time-stamping PORT [index N qualifier precise|approx]`**\
  Show what can note the time of a packet, and which clock it takes.

- **`--get-hwtimestamp-cfg PORT`**, **`--set-hwtimestamp-cfg PORT [index N qualifier WORD] [tx TYPE] [rx-filter NAME]`**\
  Which packets get a time.

- **`--show-tunnels PORT`**\
  Show the UDP ports of tunnels that the device knows.

- **`--show-mm PORT`**, **`--set-mm PORT PARAMETER VALUE...`**\
  Frames that a more urgent one may interrupt: `pmac-enabled`, `tx-enabled`, `verify-enabled`, `verify-time`, and `tx-min-frag-size`.

### Modules, power, and shared cables

- **`-m`**, **`--module-info PORT [raw on|off] [hex on|off] [offset N] [length N] [page N] [bank N] [i2c N]`**\
  Show what a plugged-in SFP, QSFP, or CMIS module says of itself: its kind, maker, and number, its temperature and voltage, the light and current of each lane, their limits, and the alarms.

- **`--show-module PORT`**, **`--set-module PORT power-mode-policy high|auto`**\
  Whether the module may use much power.

- **`--flash-module-firmware PORT file NAME [pass N]`**\
  Put firmware on the module, from a file in `/lib/firmware`, and show how far it is.

- **`--show-pse PORT`**, **`--set-pse PORT [podl-pse-admin-control|c33-pse-admin-control enable|disable] [c33-pse-avail-pw-limit N]`**\
  The power that the port feeds into the cable.

- **`--get-plca-cfg PORT`**, **`--get-plca-status PORT`**, **`--set-plca-cfg PORT PARAMETER VALUE...`**\
  Taking turns on a cable that several devices share: `enable` (`on` or `off`), `node-id`, `node-cnt`, `to-tmr`, `burst-cnt`, and `burst-tmr`.

### Other

- **`--monitor [OPTION|--all] [PORT]`**\
  Print each change of a port's settings as it happens, of all kinds or of what *OPTION* shows, such as `-k`.

- **`-h`**, **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

An option also has the older names `--show-offload` and `--offload` (`-k` and `-K`), `--show-nfc`, `-u`, `--config-nfc`, and `-U` (`-n` and `-N`), `--show-rxfh-indir` and `--set-rxfh-indir` (`-x` and `-X`), and `--dump-module-eeprom` (`-m`).

## Exit status

0 when it worked. Otherwise it is another number, which differs by option.

## Where it works

ethtool needs the kernel of Linux or Breenix. On macOS and FreeBSD, whose ports [ifconfig(8)](ifconfig.md) sets, it says that it is not supported.

On Breenix, a driver answers for what it knows of its device: the link, its settings, the driver's name, the features, the lengths of the rings, the counters, and the permanent address. The settings of a link can be changed where the card has a PHY. When a link was up and does not return within 10 seconds of `-s` or `-r`, the kernel puts the settings before that back. The kernel refuses the rest. An older Breenix knows none of this.

## Related

[ip(8)](ip.md), [ifconfig(8)](ifconfig.md), [lspci(8)](lspci.md), [ss(8)](ss.md), [tcpdump(8)](tcpdump.md)

[Manual page](../../userland/man/pages/man8/ethtool.8) · [All commands](README.md)
