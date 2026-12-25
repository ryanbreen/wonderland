<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/showconsolefont.8. Do not edit it by hand. -->

# showconsolefont

Show the glyphs of the console's font.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [5 test cases](../../userland/showconsolefont/suite).

## Usage

```
showconsolefont [-iv] [-C device]
```

showconsolefont prints every glyph of the console's font, in the order of their positions down each column: 16 columns, or 32 for a font of more than 256 glyphs.

## Options

- **`-i`**, **`--info`**\
  Print only the size of the font: the width and height of a glyph in pixels, and the number of glyphs, as in 8x16x256.

- **`-v`**, **`--verbose`**\
  Print the number of glyphs before them. With `-i`, print the three numbers on a line each.

- **`-C`**, **`--console=device`**\
  Use this console device. Otherwise showconsolefont uses standard input, the controlling terminal, or the foreground console, whichever is a console first.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Exit status

0 on success, 1 when there is no console or it refuses a request, and 64 for a usage error.

## Notes

Run showconsolefont on the console whose font it reads. Its output shows the glyphs only there.

On Linux each glyph is printed as one of the characters from U+F000 to U+F1FF, which that console takes as positions in the font. Breenix has no such characters. There each glyph is printed as a character that the console's Unicode map gives its position, or, where the map does not name the character of the same number, as that one. A glyph that no printable character reaches is left blank. showconsolefont does not change the map to show it. Breenix's built-in typeface has no glyph table; showconsolefont says so and exits 1.

showconsolefont uses the KDFONTOP request of ioctl\_console(2), or on Breenix `GIO_FONTX` and `GIO_UNIMAP`.

## Related

[psfgettable(1)](psfgettable.md), [setfont(8)](setfont.md)

[Manual page](../../userland/man/pages/man8/showconsolefont.8) · [All commands](README.md)
