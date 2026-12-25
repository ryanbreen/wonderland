<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/mapscrn.8. Do not edit it by hand. -->

# mapscrn

Load the console's screen map.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [6 test cases](../../userland/mapscrn/suite).

## Usage

```
mapscrn [-o file] [-C device] [map-file]
```

The screen map turns each byte a program writes to the console into the character the console shows. mapscrn loads it from *map-file*.

A *map-file* of exactly 256 bytes is a direct map: byte *n* of the file is what byte *n* shows. One of exactly 512 bytes maps the 256 bytes to Unicode values, 16 bits each, least significant byte first. Any other file is text: each line names a byte and what it shows, in two columns separated by white space. A column is a number (decimal, octal with a leading 0, or hexadecimal with 0x), a quoted character such as 'A', or a Unicode value written U+XXXX. Columns after the second are ignored, a line with fewer than two is skipped, and # starts a comment. A byte the file does not name shows itself. When any value is written U+ or is over 255, the map is loaded as Unicode.

mapscrn looks up the console before it reads the file.

## Options

- **`-o`**, **`--output=file`**\
  Save the map in use to *file* before loading the new one: the 256-byte direct map, or the 512-byte Unicode map when that holds more.

- **`-C`**, **`--console=device`**\
  Use this console device. Otherwise mapscrn uses standard input, the controlling terminal, or the foreground console, whichever is a console first.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

kbd's mapscrn lists `-v` in its usage but refuses it; mapscrn here refuses it too.

## Exit status

0 on success, 1 when the console refuses the map or a line of a text map cannot be read, 65 when *map-file* cannot be found or *file* cannot be written, and 64 for an option mapscrn does not know.

## Notes

mapscrn uses the `GIO_SCRNMAP`, `PIO_SCRNMAP`, `GIO_UNISCRNMAP`, and `PIO_UNISCRNMAP` requests of ioctl\_kd(2); loading a map needs root.

Breenix serves the direct map `(GIO_SCRNMAP` and `PIO_SCRNMAP`) but not yet the Unicode map. It stores the direct map and returns it to `GIO_SCRNMAP`, but its console is UTF-8 only and does not use the map, so loading one there does not change what the screen shows. There, a Unicode map file reports `"Breenix does not provide PIO_UNISCRNMAP yet"` and exits 1, and `-o` reports that `GIO_UNISCRNMAP` is not provided and saves the direct map.

## Related

[setfont(8)](setfont.md), [setvtrgb(8)](setvtrgb.md)

[Manual page](../../userland/man/pages/man8/mapscrn.8) · [All commands](README.md)
