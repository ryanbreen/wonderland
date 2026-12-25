<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unicode_stop.1. Do not edit it by hand. -->

# unicode\_stop

Take the console out of UTF-8 mode.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [2 test cases](../../userland/unicode_stop/suite).

## Usage

```
unicode_stop
```

`unicode_stop` undoes [unicode\_start(1)](unicode_start.md) on the virtual console on standard input. Its keyboard sends single bytes, erasing takes a byte at a time, and the console reads what programs write in its default 8-bit character set. The font and the keymap stay as they are.

When standard input is another kind of terminal, or none, `unicode_stop` says on standard output that it skipped it, and changes nothing.

## Options

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

These count only as the one argument. Any other argument is ignored.

## Exit status

0 on success, and also when the terminal was skipped; 1 when the console refuses a change.

## Related

[kbd\_mode(1)](kbd_mode.md), [unicode\_start(1)](unicode_start.md), [setfont(8)](setfont.md)

[Manual page](../../userland/man/pages/man1/unicode_stop.1) · [All commands](README.md)
