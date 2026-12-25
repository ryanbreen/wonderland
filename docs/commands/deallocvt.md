<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/deallocvt.1. Do not edit it by hand. -->

# deallocvt

Release an unused virtual terminal.

Compared with **kbd 2.7.1**, the version in Debian 13, in 1 of its [5 test cases](../../userland/deallocvt/suite).

## Usage

```
deallocvt [-C DEV] [N ...]
```

Free the screen and input state associated with spare terminal N. Switch away from that terminal and finish the programs using it before requesting release. Releasing a terminal does not remove its device name. A later open can allocate a fresh screen.

Give several numbers to release several terminals. Omitting the numbers releases unused terminals and leaves busy ones alone. A terminal selected for the kernel log remains busy.

## Options

- **`-C DEV`**, **`--console=DEV`**\
  Use DEV for the request.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Print usage or the version and exit.

## Notes

On Linux, deallocvt sends the same virtual terminal requests to the kernel. macOS has no virtual terminals, so deallocvt finds no console there. When no console can be found it prints "Couldn't get a file descriptor referring to the console." and exits 1; a `-C` device that is not a console is named instead, as "Couldn't open" followed by the device.

## Related

[chvt(1)](chvt.md), [openvt(1)](openvt.md)

[Manual page](../../userland/man/pages/man1/deallocvt.1) · [All commands](README.md)
