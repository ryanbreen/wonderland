<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/getkeycodes.8. Do not edit it by hand. -->

# getkeycodes

Print the table from scancodes to keycodes.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [2 test cases](../../userland/getkeycodes/suite).

## Usage

```
getkeycodes
```

A keyboard sends scancodes, and the console turns each into a keycode, which the keymap gives a meaning. getkeycodes prints the table that does so, in rows of eight: first the plain scancodes, 00 to 7f, and then those the keyboard sends after e0. Scancodes are in hexadecimal and keycodes in decimal, and a scancode that has no keycode shows `-`.

The first rows are left out while each scancode in them is its own keycode, which the line above the table says.

## Options

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

There is no option to name a console. getkeycodes uses standard input, the controlling terminal, or the foreground console, whichever is a console first.

## Exit status

0 when the table was printed, 1 when there is no console, and 64 for an option getkeycodes does not know.

## Notes

getkeycodes uses the KDGETKEYCODE request of ioctl\_console(2).

## Related

[dumpkeys(1)](dumpkeys.md), [loadkeys(1)](loadkeys.md), [showkey(1)](showkey.md), [setkeycodes(8)](setkeycodes.md)

[Manual page](../../userland/man/pages/man8/getkeycodes.8) · [All commands](README.md)
