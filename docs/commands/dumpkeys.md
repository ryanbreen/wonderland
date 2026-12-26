<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dumpkeys.1. Do not edit it by hand. -->

# dumpkeys

Write the keyboard map of the text console.

Compared with **kbd 2.7.1**, the version in Debian 13, in 1 of its [3 test cases](../../userland/dumpkeys/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Notes](#notes) · [Exit status](#exit-status) · [Related](#related)

## Examples

Keep the keymap in a file, try another, and go back.

```sh
dumpkeys -f > before.map
loadkeys de
loadkeys -c -s before.map
```

See what the A key does in each map.

```sh
dumpkeys -f | grep 'keycode  30 ='
```

## Usage

```
dumpkeys [-1fnv] [-S N] [-c NAME] [-k|-t|-d] [-C DEVICE]
dumpkeys {-i|-l} [-C DEVICE]
```

Write what each key of the text console does, the function key strings, and the compose table, in the form of keymaps(5), which [loadkeys(1)](loadkeys.md) reads. A key without an action has no line, except with `-f`, and neither has an empty string, so loading the text leaves what such a key does by then. To go back to exactly these tables, use `-f` here and `loadkeys -c -s` there. The characters are the ones of the mode that the keyboard is in, UTF-8 or 8-bit; see [kbd\_mode(1)](kbd_mode.md). A desktop has a keyboard layout of its own, which is not in here.

## Options

- **`-1`**, **`--separate-lines`**\
  Write one line for each key in each map.

- **`-c`**, **`--charset=NAME`**\
  Name the characters from 128 to 255 by this 8-bit character set, such as iso-8859-15 or koi8-r, and start with a `charset` line. The default is iso-8859-1.

- **`-C`**, **`--console=DEVICE`**\
  Read this console.

- **`-d`**, **`--compose-only`**\
  Write only the compose table.

- **`-f`**, **`--full-table`**\
  Write one line for each key, with a column for each map.

- **`-i`**, **`--short-info`**\
  Write what the keyboard driver holds: how many maps, strings, and compose lines, and which numbers of actions it takes. Linux answers the last of these only for root, so another user gets no numbers there.

- **`-k`**, **`--keys-only`**\
  Write only the keys.

- **`-l`**, **`-s`**, **`--long-info`**\
  Write the same, and the name and number of each action, the other names that loadkeys reads, and the weights of the modifiers.

- **`-n`**, **`--numeric`**\
  Write the actions of the keys as numbers.

- **`-S`**, **`--shape=N`**\
  Write the lines in this form: 2 for the default, 4 for the one of `-f`, or 8 for the one of `-1`. Any other number is the default.

- **`-t`**, **`--funcs-only`**\
  Write only the function key strings.

- **`-v`**, **`--verbose`**\
  Accepted, and changes nothing.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

The last one of `-1`, `-f`, and `-S` wins.

## Limits

- dumpkeys does not work on macOS and FreeBSD.
- In UTF-8 mode, an 8-bit action from 0x80 to 0xff, as `loadkeys -a` loads it, comes back as the Unicode action of the same character.
- Breenix's consoles have actions with numbers of their own. Use the names when you share a map. There dumpkeys has `-C`, `-i`, `-l`, `-n`, `-f`, `-k`, `-t`, and `-d`, and refuses the others.

## Notes

Some things differ from kbd's dumpkeys on purpose:

- Where its short lines would read back to another table, as with a key that does something different under Alt than its Meta form, this one writes more lines.
- With `-1`, it lists the maps that a console does not have as VoidSymbol, and its own loadkeys refuses them. This one leaves them out.
- Its `-t` writes nothing, and its `-k` writes the strings too. This one does what each option says.
- Where a character's name would read back as another one, this one writes its number. Without `-c`, that is the Greek letter mu, U+03bc, since mu is the micro sign.
- In UTF-8 mode, an accent over 127 in a compose line is written as U+00b0, not as one byte.

When no console can be found, dumpkeys prints "Couldn't get a file descriptor referring to the console." and exits 1. A `-C` device that is not a console is named, as "Couldn't open" and the device.

## Exit status

0 on success, 1 when a request failed, and 64 when an option or an argument is wrong.

## Related

[kbd\_mode(1)](kbd_mode.md), [loadkeys(1)](loadkeys.md), [showkey(1)](showkey.md)

[Manual page](../../userland/man/pages/man1/dumpkeys.1) · [All commands](README.md)
