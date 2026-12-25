<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/kbdinfo.1. Do not edit it by hand. -->

# kbdinfo

Read or test the state of a virtual console.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [8 test cases](../../userland/kbdinfo/suite).

## Examples

Show which of the lock keys are on.

```sh
kbdinfo gkbled
```

Ask in a script whether the keyboard sends UTF-8.

```
if kbdinfo gkbmode unicode; then echo UTF-8; fi
```

## Usage

```
kbdinfo [-C device] getmode [text|graphics]
kbdinfo [-C device] gkbmode [raw|xlate|mediumraw|unicode]
kbdinfo [-C device] gkbmeta [metabit|escprefix]
kbdinfo [-C device] gkbled [scrolllock|numlock|capslock]
```

kbdinfo prints one setting of a console and its keyboard. With a value, it prints nothing, and its exit status says whether the console has that value, for use in scripts. The case of the value does not matter.

- **`getmode`**\
  Whether the console shows text or graphics.

- **`gkbmode`**\
  What the keyboard sends: scancodes (`raw`), keycodes (`mediumraw`), single bytes (`xlate`), or UTF-8 (`unicode`).

- **`gkbmeta`**\
  How the Meta key is sent: as the high bit of the character (`metabit`), or as an escape before it (`escprefix`).

- **`gkbled`**\
  The lock flags, each `on` or `off`. With a value, whether that lock is on.

## Options

- **`-C`**, **`--console=device`**\
  Use this console device. Otherwise kbdinfo uses standard input, the controlling terminal, or the foreground console, whichever is a console first.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Exit status

0 when the setting was printed, or has the value given; 1 when it does not have that value, is one kbdinfo has no name for (in which case nothing is printed), or cannot be read; and 64 for an option kbdinfo does not know.

## Notes

kbdinfo uses the KDGETMODE, KDGKBMODE, KDGKBMETA, and KDGKBLED requests of ioctl\_console(2). Where the kernel lacks one, kbdinfo reports the refusal and exits 1.

## Related

[kbd\_mode(1)](kbd_mode.md), [setleds(1)](setleds.md)

[Manual page](../../userland/man/pages/man1/kbdinfo.1) · [All commands](README.md)
