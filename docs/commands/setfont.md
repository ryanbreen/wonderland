<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/setfont.8. Do not edit it by hand. -->

# setfont

Load a bitmap font for the text console.

Compared with **kbd 2.7.1**, the version in Debian 13, in 1 of its [10 test cases](../../userland/setfont/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Files](#files) · [Limits](#limits) · [Notes](#notes) · [Exit status](#exit-status) · [Related](#related)

## Examples

Load a larger font, and go back to the default one.

```sh
setfont Lat15-Terminus32x16
setfont
```

Save the font in use with its Unicode map, try another one, and put it back.

```sh
setfont -O before.psf Lat15-VGA8
setfont before.psf
```

Double the font on a screen with very small pixels.

```sh
setfont -d Lat15-Terminus24x12
```

Load the 14-row font of a code page file.

```sh
setfont -14 880
```

## Usage

```
setfont [OPTION...] [FONT...]
```

Change the glyphs that draw text on the console. A font of another size changes how many rows and columns fit on the screen. A desktop has fonts of its own, which this leaves as they are.

Each *FONT* is a file, or the name of one in `/usr/share/consolefonts`, such as Lat15-Terminus16. The endings `.psfu`, `.psf`, `.cp`, and `.fnt`, and those of gzip, bzip2, xz, and zstd files, may be left out of such a name, and of a path. A file by the name itself comes first, also one in the current folder. With several fonts, setfont joins them in order: all must be PSF files of the same width and height, with 512 glyphs at most together.

With no *FONT* and nothing to save, map, or reset, setfont loads the font called default in that folder, or else default8x16.

A PSF file, of either version, says which characters its glyphs are for, and setfont loads that Unicode map with it. If it has no such table, setfont empties the map in use, as the original does, and Linux's console shows characters outside ASCII as question marks. Give such a font a map with `-u`, or keep the one in use with `-u none`. A file without a header has 256 glyphs, 8 pixels wide, with one byte for each row, but one of 32768 bytes is taken for what an old restorefont saves, 512 glyphs of 8 by 16 pixels. Such a font leaves the map in use as it is. A code page file, 9780 bytes long, has the same 256 glyphs with 8, 14, and 16 rows, and `-8`, `-14`, or `-16` says which to load. A font is up to 64 pixels wide and 128 high.

Saving comes first, then the screen map, the font, and the Unicode map. Loading takes root.

## Options

Each option is a word of its own. `-fv` is not `-f -v`, and `-om` is not `-o m`.

- **`-o`**, **`--output-font=FILE`**\
  Save the font in use to *FILE*. It is written as PSF version 1 if it is 8 pixels wide, up to 32 high, and has 256 or 512 glyphs, and as version 2 if not. It has no Unicode map, so use `-O` for a font to load again later.

- **`-O`**, **`--output-fullfont=FILE`**\
  The same, with the Unicode map.

- **`-om`**, **`--output-consolemap=FILE`**\
  Save the screen map in use to *FILE*, which [mapscrn(8)](mapscrn.md) describes.

- **`-ou`**, **`--output-unicodemap=FILE`**\
  Save the Unicode map in use to *FILE*, as text.

- **`-m`**, **`--consolemap=MAP`**\
  Load a screen map, a file or the name of one in `/usr/share/consoletrans`, and have the console use it. It is for programs that write another character set than UTF-8. `none` loads none.

- **`-u`**, **`--unicodemap=MAP`**\
  Load a Unicode map, a file or the name of one in `/usr/share/unimaps`, in place of the font's own. [loadunimap(8)](loadunimap.md) describes the file. `none` leaves the map in use as it is.

- **`-N`**, **`--default8x=N`**\
  Load the font with *N* rows from a code page file. With no *FONT*, use default8x*N* in place of default8x16. *N* is 1 to 32.

- **`-hN`**, **`--font-height=N`**\
  Give each character *N* rows on the screen, 1 to 32, which cuts taller glyphs off and leaves space below shorter ones. The number is a part of the word: `-h` alone shows the options.

- **`-d`**, **`--double`**\
  Make each pixel two wide and two high, for a font up to 32 pixels wide and 64 high.

- **`-f`**, **`--force`**\
  Load the *MAP* of `-u` even if it is empty.

- **`-R`**, **`--reset`**\
  Load the font that the kernel has built in, with a map for its characters. `-u none` leaves the map in use here too. `-R` takes no *FONT*.

- **`-C`**, **`--console=DEVICE`**\
  Use this console. Without it, setfont uses standard input, the terminal it runs on, or the console that is shown, whichever is a console first.

- **`-v`**, **`--verbose`**\
  Say what is loaded and saved. Given twice, also print the characters of each glyph.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Files

- **`/usr/share/consolefonts`**\
  Fonts.

- **`/usr/share/consoletrans`**\
  Screen maps.

- **`/usr/share/unimaps`**\
  Unicode maps. Debian has its own in `/usr/share/consoletrans`, from where they load by their path.

## Limits

- macOS has no text console, and FreeBSD's takes other requests, so setfont does nothing there.
- A font's file may hold 2 MiB, once it is expanded.
- Breenix's console takes one *FONT* 8 pixels wide, with 256 or 512 glyphs of up to 32 rows, and uses no screen map. It refuses `-d`, `-m`, `-v`, `-N`, and a second *FONT*, with status 1. The fonts breen-8x12 and breen-8x16 are built into setfont; `--license` shows their terms. No arguments, or `-R`, bring back the console's own typeface, which has no bitmap: it refuses `-hN`, and `-O` saves a short record for it. Other fonts are saved as PSF version 2. A font always replaces the map in use: one without a header, and `-u none`, leave no map. Without `-C`, setfont takes the console that is shown, or else the terminal it runs on. It does not check for graphics, or for a blank position 32.

## Notes

The kernel does not give back a font that is 17 to 24 pixels wide, such as the ones whose names end in x20 and x24, so `-o` and `-O` fail while one is in use, and write no file.

While the console shows graphics, setfont does nothing, and exits 0.

A console has no place for a character over U+FFFF or for a sequence of characters, so those of a font's table are left out.

When position 32 of the font is not blank, setfont warns, because the console clears the screen with that glyph.

Some things differ from kbd's setfont on purpose:

- `-R` works. The other one gives the kernel a font's name from memory it did not set, prints the kernel's error, and exits 0.
- `-d` with `-hN` doubles that height too. The other one's request is refused.
- `-hN` cuts a font over 32 rows off at row *N*. The other one shows parts of the wrong glyphs.
- The other one maps a character over U+FFFF as if its number had no more than 16 bits.
- The other one takes a file called default in the current folder for the default font.
- A font may come through a pipe, and a compressed file is known by what is in it and not by its name.

## Exit status

0 on success, and

- **`1`**\
  when there is no console, it refuses a map, or a line of a screen map is wrong,

- **`64`**\
  for a wrong command line, and for a code page file without the size to load,

- **`65`**\
  when a font or a Unicode map is damaged, fonts do not go together, a screen map is not there, or a map cannot be saved,

- **`66`**\
  when a font or a Unicode map is not there,

- **`71`**\
  when the console refuses a font, and

- **`73`**\
  when a font cannot be saved.

## Related

[loadunimap(8)](loadunimap.md), [mapscrn(8)](mapscrn.md), [psfgettable(1)](psfgettable.md), [showconsolefont(8)](showconsolefont.md)

[Manual page](../../userland/man/pages/man8/setfont.8) · [All commands](README.md)
