<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/setkeycodes.8. Do not edit it by hand. -->

# setkeycodes

Associate a keyboard scan code with a key code.

Compared with **kbd 2.7.1**, the version in Debian 13, in 1 of its [4 test cases](../../userland/setkeycodes/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Notes](#notes) · [Exit status](#exit-status) · [Related](#related)

## Examples

Give the key that sends e0 6f the key code 112, and check it.

```sh
setkeycodes e06f 112
getkeycodes
```

Swap the 1 and 2 keys of a USB keyboard.

```sh
setkeycodes 7df9e 3 7df9f 2
```

## Usage

```
setkeycodes [-C DEVICE] SCANCODE KEYCODE ...
```

Say which key code the kernel gives the key with a scan code. The keyboard map turns the key code into a character or an action. It is for a key that the kernel does not know, as on a laptop with keys of its own.

Write each *SCANCODE* in hexadecimal: xx, or e0xx for a key that sends e0 first. A *KEYCODE* is decimal, octal with a leading 0, or hexadecimal with 0x. Any number of pairs may follow each other. All of the numbers are read before the first key changes.

Press a key while showkey `-s` runs to see its scan code, and while showkey `-k` runs to see its key code. If the key code is right but the character is wrong, change the keyboard map with loadkeys.

The change is for all consoles, and lasts until the system restarts. It takes root.

## Options

- **`-C`**, **`--console=DEVICE`**\
  Use this console. Without it, setkeycodes uses standard input, the terminal it runs on, or the console that is shown, whichever is a console first.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Limits

- macOS has no text console, and FreeBSD's takes other requests, so setkeycodes does nothing there.
- On Breenix, scan codes 1 to 58 (hexadecimal) are fixed, and the others go up to 7f and from e000 to e07f. Key codes go from 0 to 255, and 0 takes the key code away. If a pair is outside of these, no key changes, and setkeycodes exits 1.

## Notes

On Linux, the keyboard's driver decides which scan codes there are and which key codes they take. For a USB keyboard they are not the ones that showkey `-s` prints, but 70000 and the number that the USB standard gives the key, 1e for the 1 key. As setkeycodes takes df80 away from a number over dfff, that key is written 7df9e here. Its driver takes key codes up to 767. A console's keyboard map has those up to 255.

An empty argument is an error here. The other setkeycodes, from kbd, takes it for 0.

## Exit status

0 on success, 1 when there is no console or it refuses a pair, 64 for an option that is wrong and for no numbers at all, and 65 for a number that is wrong or has no partner. The pairs before a refused one stay.

## Related

[dumpkeys(1)](dumpkeys.md), [getkeycodes(8)](getkeycodes.md), [loadkeys(1)](loadkeys.md), [showkey(1)](showkey.md)

[Manual page](../../userland/man/pages/man8/setkeycodes.8) · [All commands](README.md)
