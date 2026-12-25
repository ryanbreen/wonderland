<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/setfont.8. Do not edit it by hand. -->

# setfont

Load a bitmap font for the text console.

Compared with **kbd 2.7.1**, the version in Debian 13, in 1 of its [10 test cases](../../userland/setfont/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

## Usage

```
setfont [-C DEVICE] [-o SAVE] [-O SAVE] [-hN] [-u MAP] [FONT | -R]
```

Select the glyphs used to draw text on the console. A change in glyph height can change how many rows fit on screen. Desktop applications choose their own fonts.

Use a PSF1 or PSF2 file, or a raw file with 256 glyphs and one byte per row. If no file matches, breen-8x12 and breen-8x16 select the embedded fonts. Run setfont with no arguments or just a device selection to return to the built-in typeface. Without FONT or `-R`, saving leaves the font unchanged, and `-u` MAP updates only the current font's mapping.

## Options

- **`-R`**\
  Reset the typeface, cell size, and Unicode map.

- **`-hN`**\
  Use N rows per glyph, from 1 through 32. Attach the number to the option.

- **`-o SAVE`**\
  Save the current font without its Unicode mapping.

- **`-O SAVE`**\
  Save the current font with its Unicode mapping before any changes. Bitmap fonts are saved in PSF2. The built-in outline font is saved as a Breenix reset record. Supply either file as FONT to restore it.

- **`-u MAP`**\
  Read the mapping from Unicode characters to glyph positions from MAP. Each line gives a slot followed by its aliases. Numbers are decimal, octal with a leading 0, or hexadecimal with a 0x prefix. Aliases also accept U+ notation. For example, 65 65 U+0391 gives two characters the same bitmap. Comma-separated sequences are checked and skipped. Use none to omit the embedded mapping. The console maps individual characters in the Basic Multilingual Plane.

- **`-C DEVICE`**\
  Select the console device.

Breenix accepts glyphs eight pixels wide, so `-d` cannot double them. The console has no single-byte translation table for `-m`. Use `--license` for the terms covering the embedded fonts.

## Related

[fbset(1)](fbset.md), [stty(1)](stty.md)

[Manual page](../../userland/man/pages/man8/setfont.8) · [All commands](README.md)
