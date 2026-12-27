<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ifdown.8. Do not edit it by hand. -->

# ifdown

Deconfigure network interfaces.

Compared with **ifupdown 0.8.44**, the version in Debian 13, in all of its [24 test cases](../../userland/ifdown/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** The limits of [ifup(8)](ifup.md) hold for ifdown too.

## Usage

```
ifdown [option]... -a
ifdown [option]... interface[=logical]...
```

Take down network interfaces that [ifup(8)](ifup.md) configured, with the stanzas of `/etc/network/interfaces` that it used for them. The recorded name of the stanzas counts, also when *logical* is another one. An interface that is not configured is left alone, with a message. The VLANs on an interface go down before it, except those that `-X` leaves out, those that are not of the class of `--allow`, and, with `-a`, those on "no-auto-down" lines. With `--force`, as with the original, that goes for each VLAN on it that has a stanza in the file, and not only for the ones that are configured. Each goes down once. The original starts over for every stanza that the VLAN has, and then says that the device is missing. Then ifdown deletes a VLAN; [ifup(8)](ifup.md) says which names are those of VLANs.

On SIGINT, SIGTERM, or SIGHUP, ifdown waits for the command that is running and starts no other one. The interface is then recorded as not configured, as with the original, but the exit status is 1.

A command that fails has its message, and ifdown goes on with the next command. An interface whose stanzas are no longer in the file is only removed from the record, with a message.

## Options

- **`-a`**, **`--all`**\
  All interfaces that are configured, the latest first, without the ones on "no-auto-down" lines. Interfaces with the manual method of inet lose their addresses, but their links stay up.

- **`--allow CLASS`**\
  Only interfaces on "allow-CLASS" lines; the others are skipped without a message.

- **`-i`**, **`--interfaces FILE`**\
  Read *FILE* in place of `/etc/network/interfaces`.

- **`--state-dir DIR`**\
  Find in *DIR* what is configured, in place of `/run/network`.

- **`-X`**, **`--exclude PATTERN`**\
  Leave out the interfaces whose names match *PATTERN*, a pattern of the shell. The option can be given several times.

- **`-n`**, **`--no-act`**\
  Print the commands and run none of them. Nothing is written to the state directory.

- **`-v`**, **`--verbose`**\
  Print each command, to standard error, before it runs.

- **`-o`**, **`--option NAME=VALUE`**\
  Use *VALUE* for the option *NAME* in every stanza, in place of the file's value. For up, down, and the other options with commands, add a command instead.

- **`--no-mappings`**\
  Accepted for the same command line as ifup; mappings are only used there.

- **`--no-scripts`**\
  Do not run the programs in the directories `/etc/network/if-*.d`.

- **`--no-loopback`**\
  Do not define the interface lo when no stanza has the loopback method.

- **`-f`**, **`--force`**\
  Run the commands also when the interface is not configured, and those of all VLANs on it that the file has.

- **`--ignore-errors`**\
  Accepted for the same command line as ifup; ifdown always goes on.

- **`--read-environment`**\
  Take settings from the environment, as `/etc/default/networking` has them for the boot of Debian. `EXCLUDE_INTERFACES` is a list of patterns for `-X`, with blanks between them. `VERBOSE=yes` is the same as `-v`. With `CONFIGURE_INTERFACES=no`, the commands are shown and nothing is recorded, but they run all the same, as with the original. Give `-n` to run none.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-V`**, **`--version`**\
  Print the version.

## Files

- **`/etc/network/interfaces`**\
  The configuration.

- **`/etc/network/if-down.d`**, **`/etc/network/if-post-down.d`**\
  Programs that [run-parts(8)](run-parts.md) runs for each stanza, before the interface goes down and after it. With `-a`, they also run once before all interfaces and once after them, with the interface name `"--all"`.

- **`/run/network/ifstate.INTERFACE`**\
  The logical name of a configured interface. The file is locked while ifup or ifdown works on the interface.

- **`/run/network/ifstate`**\
  A line for each configured interface.

## Exit status

- **`0`**\
  The interfaces were taken down, or were not configured.

- **`1`**\
  An interface is unknown, a signal left something out, the file has an error, or the arguments are wrong.

## Where it works

On Linux, the commands of the methods run in `/bin/sh`, and need [ip(8)](ip.md) and, for some methods, others that [interfaces(5)](interfaces.5.md) names. On Breenix, the addresses, routes, and leases of IPv4 are removed with the kernel's own requests, and those of IPv6 with [ip(8)](ip.md). The method dhcp of inet6 removes the addresses that routers and DHCPv6 gave, and the kernel gives a lease back. Other systems can only use `-n`.

## Related

[interfaces(5)](interfaces.5.md), [ifup(8)](ifup.md), [ifquery(8)](ifquery.md), [ip(8)](ip.md), [run-parts(8)](run-parts.md)

[Manual page](../../userland/man/pages/man8/ifdown.8) · [All commands](README.md)
