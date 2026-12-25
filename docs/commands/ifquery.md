<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/ifquery.8. Do not edit it by hand. -->

# ifquery

Show the configuration of network interfaces.

Compared with **ifupdown 0.8.44**, the version in Debian 13, in all of its [22 test cases](../../userland/ifquery/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
ifquery [option]... interface[=logical]...
ifquery [option]... -l, --list [interface]...
ifquery [option]... --state [interface]...
```

Print the options that [interfaces(5)](interfaces.5.md) gives each *interface*, one on each line, after its name and a colon. The values are those that [ifup(8)](ifup.md) uses: an address is without its prefix, and the options that a method has when the file does not name them are there too. When the file has an option more than once, the first value has the name, and the others follow on lines of their own. Each command has its name: up for post-up too, and down for pre-down. Nothing is changed.

An *interface* is written as for [ifup(8)](ifup.md), and mappings run their scripts in the same way.

## Options

- **`-l`**, **`--list`**\
  Print the names of the interfaces on "auto" lines, or of each *interface* for which the file has a stanza or a mapping.

- **`--state`**\
  Print `interface=logical` for each interface that is configured, the latest first, or for each *interface* that is. The file is not read, and an *interface* is only a name, no pattern.

- **`-a`**, **`--all`**\
  The same as no *interface*. This needs `-l`, `--list` or `--state`.

- **`--allow CLASS`**\
  Only interfaces on "allow-CLASS" lines. For `--list`, these lines take the place of the "auto" lines.

- **`-i`**, **`--interfaces FILE`**\
  Read *FILE* in place of `/etc/network/interfaces`.

- **`--state-dir DIR`**\
  Read from *DIR* what is configured, in place of `/run/network`.

- **`-X`**, **`--exclude PATTERN`**\
  Leave out the interfaces whose names match *PATTERN*, a pattern of the shell. The option can be given several times, and has no effect on `--state`.

- **`-v`**, **`--verbose`**\
  Name each stanza and each script of a mapping, on standard error.

- **`-o`**, **`--option NAME=VALUE`**\
  Use *VALUE* for the option *NAME* in every stanza, in place of the file's value. For up, down, and the other options with commands, add a command instead.

- **`--no-mappings`**\
  Do not use the mappings. A name that only a mapping has then has no options, and is no error.

- **`--no-loopback`**\
  Do not define the interface lo when no stanza has the loopback method.

- **`--no-scripts`**, **`--ignore-errors`**\
  Accepted for the same command line as ifup. They have no effect here, as with the original.

- **`--read-environment`**\
  Take settings from the environment, as `/etc/default/networking` has them for the boot of Debian. `EXCLUDE_INTERFACES` is a list of patterns for `-X`, with blanks between them. `VERBOSE=yes` is the same as `-v`. `CONFIGURE_INTERFACES` has no effect here.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-V`**, **`--version`**\
  Print the version.

## Limits

When what ifup recorded is there and cannot be read, `--state` says so and fails. The original takes it for empty without a message.

The options of the methods that [interfaces(5)](interfaces.5.md) lists as not supported are shown too. A prefix over 32, and an address given twice, give other values for broadcast and netmask than the original. `-f` and `-n` of ifup are refused, as by the original.

## Files

- **`/etc/network/interfaces`**\
  The configuration.

- **`/run/network/ifstate`**, **`/run/network/ifstate.INTERFACE`**\
  What [ifup(8)](ifup.md) recorded.

## Exit status

- **`0`**\
  The file has every interface, or with `--state` every interface is configured.

- **`1`**\
  An interface is unknown or not configured, the script of a mapping failed, the file has an error, what ifup recorded cannot be read, or the arguments are wrong.

## Related

[interfaces(5)](interfaces.5.md), [ifup(8)](ifup.md), [ifdown(8)](ifdown.md)

[Manual page](../../userland/man/pages/man8/ifquery.8) · [All commands](README.md)
