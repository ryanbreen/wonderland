<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/loadkeys.1. Do not edit it by hand. -->

# loadkeys

Load a keyboard map for the text console.

Compared with **kbd 2.7.1**, the version in Debian 13, in 2 of its [10 test cases](../../userland/loadkeys/suite).

**Where it works:** Linux: yes · macOS: only checks and converts keymaps · FreeBSD: only checks and converts keymaps · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Files](#files) · [Environment](#environment) · [Notes](#notes) · [Exit status](#exit-status) · [Related](#related)

## Examples

Check a keymap, load it, and go back to the US one.

```sh
loadkeys -p de
loadkeys de
loadkeys us
```

Make Caps Lock another Control key.

```sh
echo 'keycode 58 = Control' | loadkeys
```

Write a binary keymap for an initial RAM disk.

```sh
loadkeys -b -u uk > uk.bmap
```

## Usage

```
loadkeys [-acdpqsuv] [-C DEVICE] [MAP...]
loadkeys {-b|-m} [-u] [MAP...]
```

Change what each key of the text console does, alone and with Shift, AltGr, Control, and Alt, and what the function keys and the compose table give. A desktop has a keyboard layout of its own, which this leaves as it is.

Each *MAP* is a file in the form of keymaps(5), or the name of one below `/usr/share/keymaps`, such as us, de, or dvorak. The endings `.kmap` and `.map`, and those of gzip, bzip2, xz, and zstd files, may be left out. With no *MAP*, or with `-`, loadkeys reads standard input. Several maps add up, and a later one wins.

All of the text is read before anything changes, so a wrong line loads nothing. The keys that the text leaves out keep what they do. A `keymaps` line in it also takes away the maps that it does not list.

The keymap is loaded for the mode that the keyboard is in, UTF-8 or 8-bit; see [kbd\_mode(1)](kbd_mode.md). Loading takes root.

## Options

- **`-a`**, **`--ascii`**\
  Load the keymap for 8-bit mode, whatever mode the keyboard is in.

- **`-b`**, **`--bkeymap`**\
  Write a binary keymap, as BusyBox's loadkmap reads it, and load nothing. It has the keys alone, without strings and the compose table.

- **`-c`**, **`--clearcompose`**\
  Clear the compose table, if the text has no compose lines.

- **`-C`**, **`--console=DEVICE`**\
  Load the keymap into this console.

- **`-d`**, **`--default`**\
  Load the keymap called defkeymap, before any *MAP*.

- **`-m`**, **`--mktable`**\
  Write the keymap as the C source of a kernel's built-in map, and load nothing.

- **`-p`**, **`--parse`**\
  Check the text, and load nothing.

- **`-q`**, **`--quiet`**\
  Undo an earlier `-v`.

- **`-s`**, **`--clearstrings`**\
  Clear the function key strings that the text does not give.

- **`-u`**, **`--unicode`**\
  Load the keymap for UTF-8 mode, whatever mode the keyboard is in. With `-b` and `-m`, characters over 127 get Unicode actions.

- **`-v`**, **`--verbose`**\
  Print each file that is read, each key that is set, and how much changed.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Limits

- macOS has no text console, so there loadkeys only checks and converts keymaps: `-p`, `-b`, and `-m`.
- Breenix's consoles have actions with numbers of their own, which dumpkeys lists. There the keymaps are us, uk, de, fr, dvorak, and files in full names, `-d` loads us, `-a` and `-v` are refused, and `-t` (`--tkeymap`) writes the keymap as text and loads nothing.

## Files

- **`/usr/share/keymaps`**\
  Where the name of a *MAP* is looked up. An `include` line looks beside the file that has it, in a folder called include one or two levels up from there, in the same places from the current folder, and in the include folders below this one.

## Environment

- **`LOADKEYS_INCLUDE_PATH`**\
  Folders for `include` lines, with a colon between them, in place of the ones below `/usr/share/keymaps`.

## Notes

Some things differ from kbd's loadkeys on purpose:

- A file that is not there is an error, and nothing is loaded. The other one goes on with the rest and exits 0.
- A number that no action has is an error, and so is a compose line whose result is not a character.
- After a `charset` line, a name such as euro stands for that character. The other one loads the character that has its byte in Latin-1.
- `-p` needs no console.

When no console can be found, loadkeys prints "Couldn't get a file descriptor referring to the console." and exits 1. A `-C` device that is not a console is named, as "Couldn't open" and the device.

## Exit status

0 on success, 1 when a request failed, and 64 when an option or an argument is wrong.

## Related

[dumpkeys(1)](dumpkeys.md), [kbd\_mode(1)](kbd_mode.md), [showkey(1)](showkey.md)

[Manual page](../../userland/man/pages/man1/loadkeys.1) · [All commands](README.md)
