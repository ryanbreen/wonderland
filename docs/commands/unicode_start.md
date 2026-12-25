<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unicode_start.1. Do not edit it by hand. -->

# unicode\_start

Put the console in UTF-8 mode.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [4 test cases](../../userland/unicode_start/suite).

## Usage

```
unicode_start [font [map]]
```

`unicode_start` puts the virtual console on standard input in UTF-8 mode. Its keyboard sends UTF-8, erasing a character in a line of input erases all of its bytes, and the console reads what programs write as UTF-8.

With *font*, it then loads that console font as [setfont(8)](setfont.md) does. *map* is a Unicode map for a font that carries none, as setfont's `-u` is. Without *font*, the font stays as it is.

When standard input is another kind of terminal, or none, `unicode_start` says on standard error that it skipped it, and changes nothing.

## Options

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

These count only as the one argument.

## Exit status

0 on success, and also when the terminal was skipped; 1 when standard input has the name of a console but does not answer as one, or refuses a change; 64 when more than two arguments are given on a console; and setfont's status when the font cannot be loaded.

## Notes

UTF-8 mode belongs to one console. The font and the keymap are common to all of them on Linux.

kbd's `unicode_start` also converts the keymap in use from an 8-bit character set to Unicode. This one leaves the keymap alone; load one with [loadkeys(1)](loadkeys.md) if the old one was for an 8-bit set. The Breenix console is always in UTF-8.

## Related

[kbd\_mode(1)](kbd_mode.md), [loadkeys(1)](loadkeys.md), [unicode\_stop(1)](unicode_stop.md), [setfont(8)](setfont.md)

[Manual page](../../userland/man/pages/man1/unicode_start.1) · [All commands](README.md)
