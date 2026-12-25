<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/setkeycodes.8. Do not edit it by hand. -->

# setkeycodes

Associate a keyboard scan code with a key code.

Compared with **kbd 2.7.1**, the version in Debian 13, in 1 of its [4 test cases](../../userland/setkeycodes/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

## Usage

```
setkeycodes [-C DEVICE] SCANCODE KEYCODE ...
```

Supply pairs of numbers. Write the scan code in hexadecimal and the key code in decimal. The keyboard map uses the resulting key code to select an action for the current modifiers. Positions 1 through 88 are fixed. Prefix an extended scan position with e0. Use keycode zero to remove an assignment.

Compare showkey `-s` with showkey `-k` before changing an assignment. If the key code is already correct but the character is wrong, check the keyboard map with dumpkeys.

## Exit status

0 on success, 1 when a request failed, and 64 when an option or an argument is wrong.

## Related

[showkey(1)](showkey.md), [loadkeys(1)](loadkeys.md)

[Manual page](../../userland/man/pages/man8/setkeycodes.8) · [All commands](README.md)
