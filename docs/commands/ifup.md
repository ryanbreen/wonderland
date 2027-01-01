<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ifup.8. Do not edit it by hand. -->

# ifup

Configure network interfaces.

Compared with **ifupdown 0.8.44**, the version in Debian 13, in all of its [35 test cases](../../userland/ifup/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Files](#files) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Usage

```
ifup [option]... -a
ifup [option]... interface[=logical]...
```

Configure network interfaces as `/etc/network/interfaces`, described in [interfaces(5)](interfaces.5.md), says. Each *interface* is the name of a device, and *logical* is the name of the stanzas to use for it. Without it, they have the name of the device. A mapping of the file whose pattern matches that name puts another in its place. All stanzas of that name are used, in the order of the file.

An *interface* with a slash is a pattern, as [interfaces(5)](interfaces.5.md) describes. It stands for each device that matches it.

An interface that is already configured is left alone, with a message. A VLAN such as eth0.5 first brings up the interface that it is on, if the file has a stanza for that one and `-X` does not leave it out. The part of such a name after the dot is a number, so br.prod is no VLAN; for the partitions of an InfiniBand device, it can be hexadecimal. The name of such a device starts with ib, or the system says that it is one.

On SIGINT, SIGTERM, or SIGHUP, ifup waits for the command that is running, starts no other one, and records an interface that is not complete as not configured. A second signal ends the wait too. When nobody reads what ifup prints, it goes on, so the record stays right.

When a command fails, ifup stops with that interface, records that it is not configured, and goes on with the next one. What the commands before it did stays, as with the original. A stanza that gives twice an option which its interface cannot do without, such as mtu for the static method of inet, or that gives a tunnel an address which cannot work, is refused before any of its commands runs. For other options, such as gateway, the first value counts, with a message, and the interface comes up. [interfaces(5)](interfaces.5.md) lists them. A setting for IPv6 that [sysctl(8)](sysctl.md) refuses, or an MTU for IPv6 that is too small, or too large for the device, has its message and does not stop the interface, as with the original.

## Options

- **`-a`**, **`--all`**\
  All interfaces on "auto" lines, in the order of the file.

- **`--allow CLASS`**\
  Only interfaces on "allow-CLASS" lines; the others are skipped without a message. With `-a`, these lines take the place of the "auto" lines.

- **`-i`**, **`--interfaces FILE`**\
  Read *FILE* in place of `/etc/network/interfaces`.

- **`--state-dir DIR`**\
  Record in *DIR* what is configured, in place of `/run/network`. The directory is made if only its last part is missing.

- **`-X`**, **`--exclude PATTERN`**\
  Leave out the interfaces whose names match *PATTERN*, a pattern of the shell. The option can be given several times.

- **`-n`**, **`--no-act`**\
  Print the commands and run none of them. The scripts of mappings run all the same, because the rest depends on them. Nothing is written to the state directory.

- **`-v`**, **`--verbose`**\
  Print each command, to standard error, before it runs.

- **`-o`**, **`--option NAME=VALUE`**\
  Use *VALUE* for the option *NAME* in every stanza, in place of the file's value. For up, down, and the other options with commands, add a command instead.

- **`--no-mappings`**\
  Do not use the mappings.

- **`--no-scripts`**\
  Do not run the programs in the directories `/etc/network/if-*.d`.

- **`--no-loopback`**\
  Do not define the interface lo when no stanza has the loopback method.

- **`-f`**, **`--force`**\
  Configure the interface also when it is configured already. Such an interface stays configured when a command fails, and the status is 0. As in the original, it then counts as configured by the name that was given last, also when a command of pre-up failed, and [ifdown(8)](ifdown.md) runs the commands of that one.

- **`--ignore-errors`**\
  Go on after a command that fails, and use the first value of any option that a stanza gives twice.

- **`--read-environment`**\
  Take settings from the environment, as `/etc/default/networking` has them for the boot of Debian. `EXCLUDE_INTERFACES` is a list of patterns for `-X`, with blanks between them. `VERBOSE=yes` is the same as `-v`. With `CONFIGURE_INTERFACES=no`, the commands are shown and nothing is recorded, but they run all the same, as with the original. Give `-n` to run none.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-V`**, **`--version`**\
  Print the version.

## Limits

Each file is limited to 1 MiB, and all files together to 65,536 lines. Interface names consist of letters, digits, and the characters `_` . : `-` + @ , %, because they become part of commands for the shell; bytes that are not ASCII are accepted too. The commands that make a tunnel are those of the original, and need an [ip(8)](ip.md) that can make its kind. The program wpa\_supplicant(8) has no counterpart here.

The original takes a name such as br.prod for a VLAN too, and ifdown then deletes that device. After a signal, it can leave an interface recorded as configured when the programs of if-up.d did not run, with `--ignore-errors`, or after a second signal.

## Files

- **`/etc/network/interfaces`**\
  The configuration.

- **`/etc/network/if-pre-up.d`**, **`/etc/network/if-up.d`**\
  Programs that [run-parts(8)](run-parts.md) runs for each stanza, before the interface comes up and after it. With `-a`, they also run once before all interfaces and once after them, with the interface name `"--all"`.

- **`/run/network/ifstate.INTERFACE`**\
  The logical name of a configured interface. The file is locked while ifup or ifdown works on the interface.

- **`/run/network/ifstate`**\
  A line for each configured interface.

## Exit status

- **`0`**\
  Every interface was configured, had been configured before, or was mapped to a name that the file does not have.

- **`1`**\
  An interface failed or has no stanza, a signal left something out, the file has an error, or the arguments are wrong.

## Where it works

On Linux, the commands of the methods run in `/bin/sh`, and need [ip(8)](ip.md), [sysctl(8)](sysctl.md), and, for some methods, others that [interfaces(5)](interfaces.5.md) names. On Breenix, the addresses, routes, and leases of IPv4 are set with the kernel's own requests where those can do it, and DHCP is a service of the kernel. The rest, and the addresses and routes of IPv6, are set with [ip(8)](ip.md), and need a Breenix with rtnetlink(7). The kernel leases an address of IPv6 when a router says that a DHCPv6 server gives them, so the method dhcp of inet6 waits for no lease. An older Breenix has no DHCPv6. Other systems can only use `-n`.

## Related

[interfaces(5)](interfaces.5.md), [ifdown(8)](ifdown.md), [ifquery(8)](ifquery.md), [ip(8)](ip.md), [run-parts(8)](run-parts.md)

[Manual page](../../userland/man/pages/man8/ifup.8) · [All commands](README.md)
