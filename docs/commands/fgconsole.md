<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fgconsole.1. Do not edit it by hand. -->

# fgconsole

Print the foreground virtual terminal number.

Compared with **kbd 2.7.1**, the version in Debian 13, in 3 of its [5 test cases](../../userland/fgconsole/suite).

## Usage

```
fgconsole [-C device] [-n]
```

Print the number of the virtual terminal currently on the display. This can differ from the terminal attached to the calling shell.

## Options

- **`-n`**, **`--next-available`**\
  Report an available terminal number instead. The query does not reserve the terminal. Another program can claim it before you do. If every terminal is open, the command reports an error and exits 1.

- **`-C`**, **`--console=device`**\
  Query this console device.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Notes

On Linux, fgconsole sends the same virtual terminal requests to the kernel. macOS has no virtual terminals, so fgconsole finds no console there. When no console can be found it prints "Couldn't get a file descriptor referring to the console." and exits 1; a `-C` device that is not a console is named instead, as "Couldn't open" followed by the device.

An option it does not know is reported with the usage summary on standard error, and fgconsole exits 64.

## Related

[chvt(1)](chvt.md), [openvt(1)](openvt.md)

[Manual page](../../userland/man/pages/man1/fgconsole.1) · [All commands](README.md)
