<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/resizecons.8. Do not edit it by hand. -->

# resizecons

Change the size of the text consoles.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [7 test cases](../../userland/resizecons/suite).

**Where it works:** Linux: yes, except in a PC's text mode · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Give the consoles the size that most programs expect.

```sh
resizecons 80x25
```

See what size the first one has.

```sh
stty -F /dev/tty1 size
```

Have 50 rows, with the columns as they are.

```sh
resizecons -lines 50
```

## Usage

```
resizecons COLSxROWS
resizecons COLS ROWS
resizecons -lines ROWS
```

Give all text consoles *COLS* columns and *ROWS* rows, and tell the programs on them. It takes root, or a login on one of them.

The kernel draws the consoles in the upper left part of the screen, with the font that they have. They cannot be larger than the screen has room for, so a larger size is refused with "Invalid argument". [setfont(8)](setfont.md) with a smaller font makes room for more rows and columns.

The size lasts until something else changes it, such as another font. With a desktop, the consoles are those that Ctrl+Alt+F3 and the like show, and the windows of terminal programs stay as they are.

## Options

- **`-lines ROWS`**\
  Keep the columns, and change only the rows. *ROWS* is 25, 28, 30, 34, 36, 40, 44, 50, or 60.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Limits

- In the text mode of a PC's video card, which Linux uses on an old PC, or on one that was started with the nomodeset setting, the card has to change too, and resizecons does not program video cards. It looks in the current folder for a file named *COLS*x*ROWS*, which restoretextmode(8) wrote there, as the original does. With or without it, resizecons leaves the consoles as they are, and exits 1.
- macOS and FreeBSD have no consoles of this kind, so resizecons does nothing there.

## Exit status

0 if the consoles have the new size. Otherwise, 1.

## Notes

The original, from kbd, is only for the text mode of a PC. On other screens it asks for the same file, and does not change the size.

Each number ends at the first character that is no digit, and is 0 if there is none, so 80x is an error about the rows. The messages name resizecons twice, as the original's do.

## Related

[setfont(8)](setfont.md), [fbset(1)](fbset.md), [stty(1)](stty.md)

[Manual page](../../userland/man/pages/man8/resizecons.8) · [All commands](README.md)
