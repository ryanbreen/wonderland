<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/wdctl.8. Do not edit it by hand. -->

# wdctl

Show the status of a hardware watchdog.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [17 test cases](../../userland/wdctl/suite).

## Examples

Show only the flags of a watchdog.

```sh
wdctl -x /dev/watchdog0
```

## Usage

```
wdctl [options] [device ...]
```

Show each watchdog's identity, its timeouts, and a table of the flags it supports, with whether each is set now and whether it was set at boot. The default device is `/dev/watchdog0`, or else `/dev/watchdog`.

Opening a watchdog device starts it, and a machine whose watchdog nobody feeds resets. So this wdctl never opens the device. It finds the watchdog in sysfs, under `/sys/dev/char` by the device's number or under `/sys/class/watchdog` by its name, and reads the files there: identity, `fw_version`, options, status, bootstatus, timeout, timeleft, pretimeout, `pretimeout_governor`, and `pretimeout_available_governors`. A file the kernel does not publish leaves its line out. A device that sysfs knows but that is no watchdog shows an empty identity and fails as the watchdog request would, with ENOTTY.

## Options

- **`-f`**, **`--flags list`**\
  Show only the flags in the comma-separated *list*, such as KEEPALIVEPING,MAGICCLOSE.

- **`-F`**, **`--noflags`**\
  Leave out the flags table.

- **`-I`**, **`--noident`**\
  Leave out the identity, the firmware version, and the governors.

- **`-n`**, **`--noheadings`**\
  Leave out the table's headings.

- **`-O`**, **`--oneline`**\
  Show everything about a device on one line, as `NAME="value"` pairs.

- **`-o`**, **`--output list`**\
  The table's columns: FLAG, DESCRIPTION, STATUS, BOOT-STATUS, and DEVICE. The list replaces the default columns. A list starting with + is refused as an unknown column (status 1), as the reference refuses it.

- **`-r`**, **`--raw`**\
  Separate the table's columns with single spaces.

- **`-T`**, **`--notimeouts`**\
  Leave out the timeouts.

- **`-x`**, **`--flags-only`**\
  Show only the flags table, as `-I` `-T` do.

- **`-g`**, **`--setpregovernor name`**\
  Choose the pre-timeout governor, by writing its name to the watchdog's `pretimeout_governor` file, before showing the status. When the governor cannot be set, on a watchdog or on a device that is none, wdctl exits with 1.

- **`-s`**, **`--settimeout seconds`**, **`-p`**, **`--setpretimeout seconds`**\
  Refused: setting a timeout needs the device open, and opening it starts the watchdog. The status is still shown, and wdctl exits with 1.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 when every device is shown, and 1 when a device cannot be found, a setting is refused or fails, or an option is wrong.

## Related

watchdog(4), sysfs(5)

[Manual page](../../userland/man/pages/man8/wdctl.8) · [All commands](README.md)
