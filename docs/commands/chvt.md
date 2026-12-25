<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chvt.1. Do not edit it by hand. -->

# chvt

Switch the visible virtual terminal.

Compared with **kbd 2.7.1**, the version in Debian 13, in 2 of its [8 test cases](../../userland/chvt/suite).

## Examples

Show the second virtual terminal.

```sh
chvt 2
```

## Usage

```
chvt [-C device] N
```

Bring virtual terminal N to the foreground and wait for the switch. The old terminal keeps its running programs. The keyboard now sends input to the new foreground terminal.

Use fgconsole to find the current number before switching. A desktop that owns the display can prevent a text console switch. The target must already be allocated.

## Options

- **`-C`**, **`--console=device`**\
  Send the switch request through this device.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Notes

On Linux, chvt sends the same virtual terminal requests to the kernel. macOS has no virtual terminals, so chvt finds no console there. When no console can be found it prints "Couldn't get a file descriptor referring to the console." and exits 1; a `-C` device that is not a console is named instead, as "Couldn't open" followed by the device.

## Related

[fgconsole(1)](fgconsole.md), [openvt(1)](openvt.md)

[Manual page](../../userland/man/pages/man1/chvt.1) · [All commands](README.md)
