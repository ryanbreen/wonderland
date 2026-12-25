<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/setvtrgb.8. Do not edit it by hand. -->

# setvtrgb

Load the virtual consoles' 16 colours.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [21 test cases](../../userland/setvtrgb/suite).

## Usage

```
setvtrgb [-C device] vga|file|-
```

setvtrgb loads the 16 colours the virtual consoles use: the VGA colours for `vga`, or the colours in *file*, or on standard input for `-`.

A decimal file has three lines, the red, green, and blue values of the 16 colours, each a list of 16 numbers from 0 to 255 separated by commas. A file whose first character is # is hexadecimal instead: 16 colours, each written #RRGGBB, one to a line.

The file is read before the console is looked up, so a problem with it is reported first. A file setvtrgb cannot open is reported as "fopen:" with the reason, and a decimal file that ends before a value as "fscanf", neither with the file name. Contents setvtrgb cannot use are reported as "Error:" with the file name, or stdin, and what is wrong.

## Options

- **`-C`**, **`--console=device`**\
  Load the colours through this console device. Otherwise setvtrgb uses standard input, the controlling terminal, or the foreground console, whichever is a console first.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Exit status

0 on success, 1 when the file cannot be read or the console refuses the colours, and 64 with no operand or an option setvtrgb does not know.

## Notes

setvtrgb uses the `PIO_CMAP` request of ioctl\_kd(2), which needs root. When no console can be found it prints "Couldn't get a file descriptor referring to the console." and exits 1.

## Related

[setterm(1)](setterm.md), [mapscrn(8)](mapscrn.md)

[Manual page](../../userland/man/pages/man8/setvtrgb.8) · [All commands](README.md)
